# caravan: a dist that lists its own packages as requirements (Bundle::CPAN does) installs:
# they're left out (cpanminus PR #503). From cpanminus's xt/prereq_cycle.t; its --showdeps
# half is in lib_install_dry_run.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");

$app->run("lib", "install", "-L", "lib", testdist($app, "SelfDep"));
is $app->exit_code, 0, "it installs" or diag $app->stderr;
is installed_version($lib, "SelfDep"), "1.00";
ok module_file($lib, "SelfDep");
ok module_file($lib, "SelfDep::Also");

done_testing;
