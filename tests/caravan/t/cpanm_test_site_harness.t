# caravan: `caravan lib install -t` runs a dist's tests and installs it when they pass. From
# cpanminus's xt/test_site_harness.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");
$app->run("lib", "install", "-L", "lib", "-t", "Hash::MultiValue");
is $app->exit_code, 0 or diag $app->stderr;
like $app->build_log, qr/^Building and testing Hash-MultiValue-[\d.]+$/m, "its tests ran";
like $app->build_log, qr/^Result: PASS$/m, "and passed";
ok installed_version($lib, "Hash-MultiValue"), "Hash-MultiValue is installed";
ok module_file($lib, "Hash::MultiValue"), "with its module";

done_testing;
