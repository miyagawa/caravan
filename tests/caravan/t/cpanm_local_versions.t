# caravan: with -l DIR, the versions installed in DIR decide: a module is upgraded from an
# older release installed there, left alone at the latest, and --reinstall rebuilds it.
# From cpanminus's xt/local_versions.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
# an empty stand-in for the site library, which -l counts as installed too
local $ENV{CARAVAN_TEST_SITE_DIR} = $app->dir->child('site')->stringify;
my $lib = $app->dir->child("perl5");
my @opt = ("-l", "perl5");
my $inode = sub { my $f = module_file($lib, "Mac::Macbinary"); $f && held_inode($f) };

$app->run_ok("lib", "install", @opt, "Mac::Macbinary");
my $latest = installed_version($lib, "Mac-Macbinary");
ok $latest, "installed Mac-Macbinary-$latest";
ok module_file($lib, "Mac::Macbinary");

# ported: cpanm needed PERL5LIB set to the local::lib; -l reads DIR itself
$app->run_ok("lib", "install", @opt, "dist:M/MI/MIYAGAWA/Mac-Macbinary-0.05.tar.gz");
is installed_version($lib, "Mac-Macbinary"), "0.05";

$app->run_ok("lib", "install", @opt, "Mac::Macbinary");
is installed_version($lib, "Mac-Macbinary"), $latest, "upgraded";
ok !installed($lib)->{"Mac-Macbinary-0.05"}, "0.05 replaced";

# ported: cpanm's harness added --reinstall to every run; without it the latest stays
my $before = $inode->();
$app->run_ok("lib", "install", @opt, "Mac::Macbinary");
like $app->stderr, qr/Mac::Macbinary is up to date\. \(\Q$latest\E\)/;
is $inode->(), $before, "not installed again";

$app->run_ok("lib", "install", @opt, "--reinstall", "Mac::Macbinary");
is installed_version($lib, "Mac-Macbinary"), $latest;
ok module_file($lib, "Mac::Macbinary"), "Mac/Macbinary.pm is there after the reinstall";
isnt $inode->(), $before, "reinstalled";

done_testing;
