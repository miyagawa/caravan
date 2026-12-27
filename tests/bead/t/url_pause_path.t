# bead: a cpanfile `url` to an archive under a mirror's authors/id/ names a PAUSE release.
# The release's build from any mirror is that archive's build: the pin took only a build
# that was asked for by the same url, so with the release already built from a mirror the
# install ended in "didn't install".
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use IO::Compress::Gzip qw(gzip $GzipError);

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;

for my $name (qw(one two)) {
    my $build = $dir->child("build/Bead-Test-UrlPause-1");
    $build->child('lib/Bead/Test')->mkpath;
    $build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::UrlPause", VERSION => "1");\n});
    $build->child('lib/Bead/Test/UrlPause.pm')->spew(qq{package Bead::Test::UrlPause;\nour \$VERSION = "1";\n1;\n});
    my $root = $dir->child($name);
    my $authors = $root->child('authors/id/L/LO/LOCAL');
    $authors->mkpath;
    # one archive on both mirrors, byte for byte: another archive under the same PAUSE path
    # is another build (url_pause_path_other_host.t)
    if ($name eq 'one') {
        system("tar", "-C", $dir->child("build"), "-czf", $authors->child("Bead-Test-UrlPause-1.tar.gz"), "Bead-Test-UrlPause-1") == 0 or die;
    } else {
        $dir->child('one/authors/id/L/LO/LOCAL/Bead-Test-UrlPause-1.tar.gz')->copy($authors->child("Bead-Test-UrlPause-1.tar.gz"));
    }
    $root->child('modules')->mkpath;
    my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", "Bead::Test::UrlPause", 1, "L/LO/LOCAL/Bead-Test-UrlPause-1.tar.gz");
    gzip \$text => $root->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
}

# built from a mirror's index
$app->write_cpanfile("mirror 'file:one';\nrequires 'Bead::Test::UrlPause';\n");
$app->cmd_ok($bead, 'install');

# another project pins the release by a url on another mirror
my $other = cli(clean => 1);
$other->dir->child('.state')->remove_tree({ safe => 0 });
symlink $dir->child('.state'), $other->dir->child('.state') or die $!;
my $url = "file://" . $dir->child('two/authors/id/L/LO/LOCAL/Bead-Test-UrlPause-1.tar.gz');
$other->write_cpanfile("requires 'Bead::Test::UrlPause', url => '$url';\n");
$other->cmd($bead, 'install');
is $other->exit_code, 0, "a url to the PAUSE release installs" or diag $other->stdout, $other->stderr;
like $other->stdout . $other->stderr, qr/all reused|^Up to date/m, "with the build of it there is";
like $other->dir->child('cpanfile.snapshot')->slurp, qr{pathname: L/LO/LOCAL/Bead-Test-UrlPause-1\.tar\.gz};
$other->cmd($bead, "exec", "perl", "-MBead::Test::UrlPause", "-e", 'print $Bead::Test::UrlPause::VERSION');
is $other->stdout, "1";

# and the other way: built by the url first, then asked for by name
my $third = cli(clean => 1);
$third->write_cpanfile("requires 'Bead::Test::UrlPause', url => '$url';\n");
$third->cmd_ok($bead, 'install');
$third->cmd_ok($bead, 'install');
like $third->stdout . $third->stderr, qr/all reused|^Up to date/m, "a build made from the url is the pin's";

done_testing;
