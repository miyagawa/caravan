# caravan: `caravan add MODULE@SOURCE` with a local archive and a git repo (PER-82)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

plan skip_all => "no git" unless `git --version` =~ /git/;

my $app = cli();
my $dir = $app->dir;

sub dist_files {
    my ($root, $name, $module, $version) = @_;
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    $root->child($path)->parent->mkpath;
    $root->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$module", VERSION_FROM => "$path");\n});
    $root->child($path)->spew(qq{package $module;\nour \$VERSION = "$version";\n1;\n});
    $root->child('META.json')->spew(qq({"name":"$name","version":"$version","meta-spec":{"version":2},"provides":{"$module":{"file":"$path","version":"$version"}}}\n));
}

# a local archive
my $build = $dir->child('build/Caravan-Test-Src-1');
dist_files($build, 'Caravan-Test-Src', 'Caravan::Test::Src', '1');
$dir->child('vendor')->mkpath;
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('vendor/Caravan-Test-Src-1.tar.gz'), "Caravan-Test-Src-1") == 0 or die;

$app->write_cpanfile("# deps\n");
$app->run_ok("add", "Caravan::Test::Src\@./vendor/Caravan-Test-Src-1.tar.gz");
is $dir->child('cpanfile')->slurp, "# deps\nrequires 'Caravan::Test::Src', url => 'file:vendor/Caravan-Test-Src-1.tar.gz';\n", "url relative to the cpanfile";
$app->run_ok("exec", "perl", "-MCaravan::Test::Src", "-e", 'print $Caravan::Test::Src::VERSION');
is $app->stdout, "1";

# a git repo whose name isn't its module's
my $repo = $dir->child('Gt-Dist.git');
dist_files($repo, 'Caravan-Test-Gt', 'Caravan::Test::Gt', '1');
my @git = ("git", "-C", "$repo", "-c", "user.name=t", "-c", "user.email=t\@t");
system(@git, "init", "-q") == 0 or die;
system(@git, "add", "-A") == 0 && system(@git, "commit", "-qm", "one") == 0 && system(@git, "tag", "v1") == 0 or die;
dist_files($repo, 'Caravan-Test-Gt', 'Caravan::Test::Gt', '2');
system(@git, "commit", "-qam", "two") == 0 or die;

my $before = $dir->child('cpanfile')->slurp;
$app->run("add", "git+file://$repo#v1");
isnt $app->exit_code, 0, "a source with no module name fails";
like $app->stderr, qr/caravan add needs the module name for git\+file:\S+\nhelp: caravan add Its::Module\@git\+file:/, "and says how to name it";
is $dir->child('cpanfile')->slurp, $before, "the cpanfile is untouched";
$app->run("add", "Gt::Dist\@git+file://$repo#v1");
isnt $app->exit_code, 0, "a repo that doesn't provide the module named";
like $app->stderr, qr/^warning: \S+ doesn't seem to provide Gt::Dist \(it provides Caravan::Test::Gt\)$/m, "warns, saying what it provides" or diag $app->stderr;
is $dir->child('cpanfile')->slurp, $before, "the cpanfile is restored";

# named, at a ref
$app->run_ok("add", "Caravan::Test::Gt\@git+file://$repo#v1");
like $dir->child('cpanfile')->slurp, qr/^requires 'Caravan::Test::Gt', git => 'file:\/\/\Q$repo\E', ref => 'v1';$/m;
$app->run_ok("exec", "perl", "-MCaravan::Test::Gt", "-e", 'print $Caravan::Test::Gt::VERSION');
is $app->stdout, "1", "the ref's version";

# adding it again replaces the line
chomp(my $head = `git -C $repo rev-parse HEAD`);
$app->run_ok("add", "Caravan::Test::Gt\@git+file://$repo#$head");
my $cf = $dir->child('cpanfile')->slurp;
is(() = $cf =~ /Caravan::Test::Gt/g, 1, "one line for the module");
like $cf, qr/ref => '$head'/;
$app->run_ok("exec", "perl", "-MCaravan::Test::Gt", "-e", 'print $Caravan::Test::Gt::VERSION');
is $app->stdout, "2", "the new ref's build, not the stored v1 (PER-90)";

# a source edited by hand works the same, and back again: v1's build is from tag v1
my $text = $dir->child('cpanfile')->slurp;
$text =~ s/ref => '$head'/ref => 'v1'/;
$dir->child('cpanfile')->spew($text);
$app->run_ok("install");
$app->run_ok("exec", "perl", "-MCaravan::Test::Gt", "-e", 'print $Caravan::Test::Gt::VERSION');
is $app->stdout, "1", "the ref in the cpanfile decides";

$app->run("add", "Nope\@./vendor/Nope-1.tar.gz");
isnt $app->exit_code, 0;
like $app->stderr, qr/no such file/;

done_testing;
