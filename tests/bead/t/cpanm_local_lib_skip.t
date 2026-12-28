# bead: -L counts only core modules as installed: a module the site library has is
# installed into DIR anyway. From cpanminus's xt/local_lib_skip.t.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::LibDir;

my $app = cli();
my $site = $app->dir->child("site");
local $ENV{BEAD_TEST_SITE_DIR} = "$site";

$app->run("lib", "install", "Data::Dump");
is $app->exit_code, 0 or diag $app->stderr;
ok installed_version($site, "Data-Dump"), "Data::Dump is in the site library";

my $lib = $app->dir->child("lib");
$app->run("lib", "install", "-L", "lib", "Data::Dump");
is $app->exit_code, 0 or diag $app->stderr;
ok installed_version($lib, "Data-Dump"), "and -L installs it again, as it isn't core";
ok module_file($lib, "Data::Dump");

done_testing;
