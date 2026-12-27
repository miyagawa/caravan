# bead cpm install --man-pages: the man pages are there whether or not the dist is in the
# artifact repository already. A build made without them was used as it was, so
# `--man-pages` installed none. Without the option none are installed, even from a build
# that has them. cpm doesn't use a prebuilt with --man-pages.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Bead::Test::Web;

my $bead = Bead::Test::bead_bin();
my $web = Bead::Test::Web->new;
# statically installed: its man pages are made into blib/libdoc, which cpm installs (an
# ExtUtils::MakeMaker build's blib/man3 isn't installed by cpm, nor by bead cpm)
$web->release('Bead-Test-ManPage', '1.0', pod => 1, static => 1);
local $ENV{BEAD_TEST_WEB} = $web->dir;
my @install = ($bead, "cpm", "install", "--resolver", "02packages," . $web->mirror);

my $app = cli(clean => 1);
my $dir = $app->dir;
my $man = sub { my @f = glob $dir->child("$_[0]/man/man3/Bead::Test::ManPage.*"); scalar @f };

$app->cmd_ok(@install, "-L", "plain", "Bead::Test::ManPage");
ok $dir->child('plain/lib/perl5/Bead/Test/ManPage.pm')->exists, "installed";
ok !$man->('plain'), "no man page without --man-pages";

$app->cmd_ok(@install, "-L", "man", "--man-pages", "Bead::Test::ManPage");
ok $dir->child('man/lib/perl5/Bead/Test/ManPage.pm')->exists, "installed again, with --man-pages";
ok $man->('man'), "its man page is there, though it was built without one before";

$app->cmd_ok(@install, "-L", "plain2", "Bead::Test::ManPage");
ok $dir->child('plain2/lib/perl5/Bead/Test/ManPage.pm')->exists, "and once more without";
ok !$man->('plain2'), "no man page, though the build has one now";

$app->cmd_ok(@install, "-L", "man2", "--man-pages", "Bead::Test::ManPage");
ok $man->('man2'), "--man-pages from the build that has them";

done_testing;
