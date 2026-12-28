# bead: `bead run --with` takes what `bead add` takes: a module (`Foo/Bar.pm` as perl names
# its file, a version, a range), or a module from a source (`Foo@./dir`, `Foo@./x.tar.gz`,
# `Foo@dist:AUTHOR/Foo-1.0.tar.gz`, `Foo@git+URL#REF`), in a project and outside one. A
# relative path is the caller's, wherever the project's root is.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::Web;

plan skip_all => "no git" unless `git --version` =~ /git/;

delete $ENV{BEAD_PERL};
local $ENV{BEAD_NO_AUDIT} = 1;

my $web = Bead::Test::Web->new;
$web->release('Bead-Test-Base', '1');
$web->release('Bead-Test-Mf', '1');
$web->release('Bead-Test-Pd', '1');
$web->release('Bead-Test-Pd', '2');
local $ENV{BEAD_TEST_WEB} = $web->dir;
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
dist_files($src->child('Bead-Test-Src'), 'Bead-Test-Src', 'Bead::Test::Src', '1');
dist_files($src->child('build/Bead-Test-Arc-1'), 'Bead-Test-Arc', 'Bead::Test::Arc', '1');
system("tar", "-C", $src->child('build'), "-czf", $src->child('Bead-Test-Arc-1.tar.gz'), "Bead-Test-Arc-1") == 0 or die;
my $repo = $src->child('Bead-Test-Gt.git');
dist_files($repo, 'Bead-Test-Gt', 'Bead::Test::Gt', '1');
my @git = ("git", "-C", "$repo", "-c", "user.name=t", "-c", "user.email=t\@t");
system(@git, "init", "-q") == 0 or die;
system(@git, "add", "-A") == 0 && system(@git, "commit", "-qm", "one") == 0 && system(@git, "tag", "v1") == 0 or die;
dist_files($repo, 'Bead-Test-Gt', 'Bead::Test::Gt', '2');
system(@git, "commit", "-qam", "two") == 0 or die;

my %with = (
    'Bead::Test::Src' => "Bead::Test::Src\@$src/Bead-Test-Src",
    'Bead::Test::Arc' => "Bead::Test::Arc\@$src/Bead-Test-Arc-1.tar.gz",
    'Bead::Test::Gt'  => "Bead::Test::Gt\@git+file://$repo#v1",
    'Bead::Test::Pd'  => "Bead::Test::Pd\@dist:BEADTEST/Bead-Test-Pd-1.tar.gz",
    'Bead::Test::Mf'  => "Bead/Test/Mf.pm",
);
my %version = ('Bead::Test::Src' => 1, 'Bead::Test::Arc' => 1, 'Bead::Test::Gt' => 1, 'Bead::Test::Pd' => 1, 'Bead::Test::Mf' => 1);
my $probe = sub { my $m = shift; qq{require $m; print "$m \$${m}::VERSION\\n"} };

# (a home of its own: a run from a subdirectory has the same one)
my $project = cli(clean => 1, own_home => 1);
$project->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::Base';\n");
$project->run_ok("install");
my %before = map { $_ => $project->dir->child($_)->slurp_raw } qw(cpanfile cpanfile.snapshot);
my $outside = cli(clean => 1);
# outside a project, a module comes from the stand-in CPAN's index, which no cpanfile names
sub outside { local $ENV{BEAD_INDEX} = $mirror; $outside->run(@_) }

for my $m (sort keys %with) {
    $project->run("run", "--with", $with{$m}, "-e", $probe->($m) . '; require Bead::Test::Base');
    is $project->exit_code, 0, "in a project: --with $with{$m}" or diag $project->stderr;
    is $project->stdout, "$m $version{$m}\n", "... runs with it";
    is $project->dir->child($_)->slurp_raw, $before{$_}, "... and $_ is as it was" for qw(cpanfile cpanfile.snapshot);

    outside("run", "--with", $with{$m}, "-e", $probe->($m));
    is $outside->exit_code, 0, "outside a project: --with $with{$m}" or diag $outside->stderr;
    is $outside->stdout, "$m $version{$m}\n", "... runs with it";
}
ok !$outside->dir->child('cpanfile')->exists, "outside a project, no project is started";

# a relative path is the caller's: from a subdirectory of the project, and outside one
my $rel = $src->child('Bead-Test-Src')->relative($project->dir->child('sub'));
$project->dir->child('sub')->mkpath;
$project->run_in_dir('sub', "run", "--with", "Bead::Test::Src\@$rel", "-e", $probe->('Bead::Test::Src'));
is $project->exit_code, 0, "in a project's subdirectory: --with Bead::Test::Src\@$rel" or diag $project->stderr;
is $project->stdout, "Bead::Test::Src 1\n";
my $orel = $src->child('Bead-Test-Src')->relative($outside->dir);
outside("run", "--with", "Bead::Test::Src\@$orel", "-e", $probe->('Bead::Test::Src'));
is $outside->exit_code, 0, "outside a project: --with Bead::Test::Src\@$orel" or diag $outside->stderr;
is $outside->stdout, "Bead::Test::Src 1\n";

# what bead add refuses, --with refuses, naming --with
$project->run("run", "--with", "$src/Bead-Test-Src", "-e", 1);
isnt $project->exit_code, 0, "a source without a module name";
like $project->stderr, qr/bead run --with needs the module name for \S+\nhelp: bead run --with Bead::Test::Src\@\S+/, "says how to name it" or diag $project->stderr;
$project->run("run", "--with", "Bead::Test::Src\@./no-such-dir", "-e", 1);
isnt $project->exit_code, 0, "a path that isn't there";
like $project->stderr, qr/no such file or directory/;

done_testing;
