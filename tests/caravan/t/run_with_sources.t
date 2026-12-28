# caravan: `caravan run --with` takes what `caravan add` takes: a module (`Foo/Bar.pm` as perl names
# its file, a version, a range), or a module from a source (`Foo@./dir`, `Foo@./x.tar.gz`,
# `Foo@dist:AUTHOR/Foo-1.0.tar.gz`, `Foo@git+URL#REF`), in a project and outside one. A
# relative path is the caller's, wherever the project's root is.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;

plan skip_all => "no git" unless `git --version` =~ /git/;

delete $ENV{CARAVAN_PERL};
local $ENV{CARAVAN_NO_AUDIT} = 1;

my $web = Caravan::Test::Web->new;
$web->release('Caravan-Test-Base', '1');
$web->release('Caravan-Test-Mf', '1');
$web->release('Caravan-Test-Pd', '1');
$web->release('Caravan-Test-Pd', '2');
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

sub dist_files {
    my ($root, $name, $module, $version) = @_;
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    $root->child($path)->parent->mkpath;
    $root->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$module", VERSION_FROM => "$path");\n});
    $root->child($path)->spew(qq{package $module;\nour \$VERSION = "$version";\n1;\n});
    $root->child('META.json')->spew(qq({"name":"$name","version":"$version","meta-spec":{"version":2},"provides":{"$module":{"file":"$path","version":"$version"}}}\n));
}

# the sources, outside both the projects below
my $src = Path::Tiny->tempdir(CLEANUP => !$ENV{NO_CLEANUP});
dist_files($src->child('Caravan-Test-Src'), 'Caravan-Test-Src', 'Caravan::Test::Src', '1');
dist_files($src->child('build/Caravan-Test-Arc-1'), 'Caravan-Test-Arc', 'Caravan::Test::Arc', '1');
system("tar", "-C", $src->child('build'), "-czf", $src->child('Caravan-Test-Arc-1.tar.gz'), "Caravan-Test-Arc-1") == 0 or die;
my $repo = $src->child('Caravan-Test-Gt.git');
dist_files($repo, 'Caravan-Test-Gt', 'Caravan::Test::Gt', '1');
my @git = ("git", "-C", "$repo", "-c", "user.name=t", "-c", "user.email=t\@t");
system(@git, "init", "-q") == 0 or die;
system(@git, "add", "-A") == 0 && system(@git, "commit", "-qm", "one") == 0 && system(@git, "tag", "v1") == 0 or die;
dist_files($repo, 'Caravan-Test-Gt', 'Caravan::Test::Gt', '2');
system(@git, "commit", "-qam", "two") == 0 or die;

my %with = (
    'Caravan::Test::Src' => "Caravan::Test::Src\@$src/Caravan-Test-Src",
    'Caravan::Test::Arc' => "Caravan::Test::Arc\@$src/Caravan-Test-Arc-1.tar.gz",
    'Caravan::Test::Gt'  => "Caravan::Test::Gt\@git+file://$repo#v1",
    'Caravan::Test::Pd'  => "Caravan::Test::Pd\@dist:CARAVANTEST/Caravan-Test-Pd-1.tar.gz",
    'Caravan::Test::Mf'  => "Caravan/Test/Mf.pm",
);
my %version = ('Caravan::Test::Src' => 1, 'Caravan::Test::Arc' => 1, 'Caravan::Test::Gt' => 1, 'Caravan::Test::Pd' => 1, 'Caravan::Test::Mf' => 1);
my $probe = sub { my $m = shift; qq{require $m; print "$m \$${m}::VERSION\\n"} };

# (a home of its own: a run from a subdirectory has the same one)
my $project = cli(clean => 1, own_home => 1);
$project->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::Base';\n");
$project->run_ok("install");
my %before = map { $_ => $project->dir->child($_)->slurp_raw } qw(cpanfile cpanfile.snapshot);
my $outside = cli(clean => 1);
# outside a project, a module comes from the stand-in CPAN's index, which no cpanfile names
sub outside { local $ENV{CARAVAN_INDEX} = $mirror; $outside->run(@_) }

for my $m (sort keys %with) {
    $project->run("run", "--with", $with{$m}, "-e", $probe->($m) . '; require Caravan::Test::Base');
    is $project->exit_code, 0, "in a project: --with $with{$m}" or diag $project->stderr;
    is $project->stdout, "$m $version{$m}\n", "... runs with it";
    is $project->dir->child($_)->slurp_raw, $before{$_}, "... and $_ is as it was" for qw(cpanfile cpanfile.snapshot);

    outside("run", "--with", $with{$m}, "-e", $probe->($m));
    is $outside->exit_code, 0, "outside a project: --with $with{$m}" or diag $outside->stderr;
    is $outside->stdout, "$m $version{$m}\n", "... runs with it";
}
ok !$outside->dir->child('cpanfile')->exists, "outside a project, no project is started";

# a relative path is the caller's: from a subdirectory of the project, and outside one
my $rel = $src->child('Caravan-Test-Src')->relative($project->dir->child('sub'));
$project->dir->child('sub')->mkpath;
$project->run_in_dir('sub', "run", "--with", "Caravan::Test::Src\@$rel", "-e", $probe->('Caravan::Test::Src'));
is $project->exit_code, 0, "in a project's subdirectory: --with Caravan::Test::Src\@$rel" or diag $project->stderr;
is $project->stdout, "Caravan::Test::Src 1\n";
my $orel = $src->child('Caravan-Test-Src')->relative($outside->dir);
outside("run", "--with", "Caravan::Test::Src\@$orel", "-e", $probe->('Caravan::Test::Src'));
is $outside->exit_code, 0, "outside a project: --with Caravan::Test::Src\@$orel" or diag $outside->stderr;
is $outside->stdout, "Caravan::Test::Src 1\n";

# what caravan add refuses, --with refuses, naming --with
$project->run("run", "--with", "$src/Caravan-Test-Src", "-e", 1);
isnt $project->exit_code, 0, "a source without a module name";
like $project->stderr, qr/caravan run --with needs the module name for \S+\nhelp: caravan run --with Caravan::Test::Src\@\S+/, "says how to name it" or diag $project->stderr;
$project->run("run", "--with", "Caravan::Test::Src\@./no-such-dir", "-e", 1);
isnt $project->exit_code, 0, "a path that isn't there";
like $project->stderr, qr/no such file or directory/;

done_testing;
