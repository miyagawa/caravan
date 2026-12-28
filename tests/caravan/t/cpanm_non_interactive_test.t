# caravan: tests run with NONINTERACTIVE_TESTING set (CPAN-Dummy-Test-NonInteractive's test
# otherwise reads STDIN, and dies by alarm after 5 seconds). From cpanminus's
# xt/non_interactive_test.t, which ran with --test-only (declined): here with -t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");

$app->run("lib", "install", "-t", "-L", "lib", testdist($app, "CPAN-Dummy-Test-NonInteractive"));
is $app->exit_code, 0 or diag $app->stderr;
like $app->build_log, qr/^Result: PASS$/m, "its tests ran and passed";
ok installed_version($lib, "CPAN-Dummy-Test-NonInteractive"), "installed";

done_testing;
