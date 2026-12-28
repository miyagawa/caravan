# caravan: -L counts only core modules as installed: a module the perl's site library has is
# installed into DIR anyway, while -l counts the site library and leaves it.
# From cpanminus's xt/local_lib_skip.t. Only under the throwaway scratch perl: it installs
# into its real site library.
use strict;
use Caravan::Test;
BEGIN { Caravan::Test::site_perl_required() }
use Test::More;
use Config;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

delete $ENV{CARAVAN_TEST_SITE_DIR};
my $app = cli();
my $lib = $app->dir->child("lib");
my $sitelib = $Config{installsitelib};

$app->run_ok("lib", "install", "--perl", $^X, "Data::Dump");
ok -e "$sitelib/Data/Dump.pm", "Data::Dump is in the site library";

# the control: -l counts the site library
$app->run_ok("lib", "install", "--perl", $^X, "-l", "lib", "Data::Dump");
like $app->stderr, qr/^Data::Dump is up to date\./m, "-l sees the site library's Data::Dump";
ok !module_file($lib, "Data::Dump"), "and installs nothing into DIR";

$app->run_ok("lib", "install", "--perl", $^X, "-L", "lib", "Data::Dump");
ok installed_version($lib, "Data-Dump"), "-L installs it again, as it isn't core";
ok module_file($lib, "Data::Dump");

done_testing;
