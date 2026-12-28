# caravan: `caravan lib uninstall [-l DIR]` removes what a dist's .packlist lists from the site
# library or a lib, and only there: a copy in another lib stays. From cpanminus's
# xt/uninstall.t; CARAVAN_TEST_SITE_DIR stands in for the site library. Its dual-life and
# shared bin/ steps need a real site library: cpanm_uninstall_site.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $dir = $app->dir;
my $site = $dir->child("site");
my $lib = $dir->child("lib");
local $ENV{CARAVAN_TEST_SITE_DIR} = "$site";

$app->run("lib", "uninstall", "NonExistent");
isnt $app->exit_code, 0, "a module that isn't installed";
like $app->stderr, qr/^error: NonExistent isn't installed in \Q$site\E/m, "is not found";

$app->run("lib", "uninstall", "utf8");
isnt $app->exit_code, 0, "a core module";
like $app->stderr, qr/^error: utf8 is part of perl itself \(core\)/m, "is not found in the site library";

# the site library
$app->run_ok("lib", "install", "Hash::MultiValue");
ok my $file = module_file($site, "Hash::MultiValue"), "installed into the site library";
$app->run_ok("lib", "uninstall", "Hash::MultiValue");
like $app->stderr, qr/^Removed Hash-MultiValue-[\d.]+ \(\d+ files\) from \Q$site\E/m;
ok !-e $file, "and removed from it";
is installed_version($site, "Hash-MultiValue"), undef, "with its install record";

# -l DIR
$app->run_ok("lib", "install", "-L", "lib", "Hash::MultiValue");
ok $file = module_file($lib, "Hash::MultiValue"), "installed into lib";
$app->run_ok("lib", "uninstall", "-l", "lib", "Hash::MultiValue");
like $app->stderr, qr/^Removed Hash-MultiValue-[\d.]+ \(\d+ files\) from (?:\/private)?\Q$lib\E$/m;
ok !-e $file, "and removed from it";

# shadow installs: in both, removed from lib only
$app->run_ok("lib", "install", "Hash::MultiValue");
$app->run_ok("lib", "install", "-L", "lib", "Hash::MultiValue");
my $site_file = module_file($site, "Hash::MultiValue");
ok $file = module_file($lib, "Hash::MultiValue"), "installed in both";
$app->run_ok("lib", "uninstall", "-l", "lib", "Hash::MultiValue");
ok !-e $file, "uninstall -l lib removes lib's";
ok $site_file && -e $site_file, "and leaves the site library's";
ok installed_version($site, "Hash-MultiValue"), "with its install record";

# a dist with a script: its bin/ file goes too
$app->run_ok("lib", "install", "-L", "lib", "Module::CoreList");
ok $file = module_file($lib, "Module::CoreList"), "Module::CoreList in lib";
ok +(() = glob("$lib/bin/corelist*")), "with bin/corelist (named corelist5.x.y by a perl built with versiononly)";
$app->run_ok("lib", "uninstall", "-l", "lib", "Module::CoreList");
ok !-e $file, "Module/CoreList.pm is removed";
ok !(() = glob("$lib/bin/corelist*")), "and bin/corelist";

done_testing;
