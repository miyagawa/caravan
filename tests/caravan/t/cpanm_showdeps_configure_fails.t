# caravan: a target that fails to configure fails the install, and installs nothing; one
# that configures installs. From cpanminus's xt/showdeps_configure_fails.t (cpanminus
# #433); its --showdeps form is in lib_install_dry_run.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");

$app->run("lib", "install", "-L", "lib", testdist($app, "ConfigureFails"));
isnt $app->exit_code, 0, "a failed configure fails the install";
like $app->stderr, qr/Configuring .* failed/;
is_deeply [ keys %{ installed($lib) } ], [], "nothing is installed";

$app->run("lib", "install", "-L", "lib", testdist($app, "HelloWorld-0.01"));
is $app->exit_code, 0, "one that configures doesn't" or diag $app->stderr;
is installed_version($lib, "HelloWorld"), "0.01", "and is installed";

done_testing;
