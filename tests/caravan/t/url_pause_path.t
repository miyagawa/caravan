# caravan: a cpanfile `url` to an archive under a mirror's authors/id/ names a PAUSE release.
# The release's build from any mirror is that archive's build: the pin took only a build
# that was asked for by the same url, so with the release already built from a mirror the
# install ended in "didn't install".
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);

my $app = cli(clean => 1);
my $dir = $app->dir;

for my $name (qw(one two)) {
    my $build = $dir->child("build/Caravan-Test-UrlPause-1");
    $build->child('lib/Caravan/Test')->mkpath;
    $build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::UrlPause", VERSION => "1");\n});
    $build->child('lib/Caravan/Test/UrlPause.pm')->spew(qq{package Caravan::Test::UrlPause;\nour \$VERSION = "1";\n1;\n});
    my $root = $dir->child($name);
    my $authors = $root->child('authors/id/L/LO/LOCAL');
    $authors->mkpath;
    # one archive on both mirrors, byte for byte: another archive under the same PAUSE path
    # is another build (url_pause_path_other_host.t)
    if ($name eq 'one') {
        system("tar", "-C", $dir->child("build"), "-czf", $authors->child("Caravan-Test-UrlPause-1.tar.gz"), "Caravan-Test-UrlPause-1") == 0 or die;
    } else {
        $dir->child('one/authors/id/L/LO/LOCAL/Caravan-Test-UrlPause-1.tar.gz')->copy($authors->child("Caravan-Test-UrlPause-1.tar.gz"));
    }
    $root->child('modules')->mkpath;
    my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", "Caravan::Test::UrlPause", 1, "L/LO/LOCAL/Caravan-Test-UrlPause-1.tar.gz");
    gzip \$text => $root->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
}

# built from a mirror's index
$app->write_cpanfile("mirror 'file:one';\nrequires 'Caravan::Test::UrlPause';\n");
$app->run_ok('install');

# another project pins the release by a url on another mirror
my $other = cli(clean => 1);
$other->dir->child('.state')->remove_tree({ safe => 0 });
symlink $dir->child('.state'), $other->dir->child('.state') or die $!;
my $url = "file://" . $dir->child('two/authors/id/L/LO/LOCAL/Caravan-Test-UrlPause-1.tar.gz');
$other->write_cpanfile("requires 'Caravan::Test::UrlPause', url => '$url';\n");
$other->run('install');
is $other->exit_code, 0, "a url to the PAUSE release installs" or diag $other->stdout, $other->stderr;
like $other->stdout . $other->stderr, qr/all reused|^Up to date/m, "with the build of it there is";
like $other->dir->child('cpanfile.snapshot')->slurp, qr{pathname: L/LO/LOCAL/Caravan-Test-UrlPause-1\.tar\.gz};
$other->run("exec", "perl", "-MCaravan::Test::UrlPause", "-e", 'print $Caravan::Test::UrlPause::VERSION');
is $other->stdout, "1";

# and the other way: built by the url first, then asked for by name
my $third = cli(clean => 1);
$third->write_cpanfile("requires 'Caravan::Test::UrlPause', url => '$url';\n");
$third->run_ok('install');
$third->run_ok('install');
like $third->stdout . $third->stderr, qr/all reused|^Up to date/m, "a build made from the url is the pin's";

done_testing;
