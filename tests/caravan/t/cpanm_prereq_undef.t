# caravan: a requirement whose version is undef counts as any version. From cpanminus's
# xt/prereq_undef.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");

$app->run("lib", "install", "-L", "lib", "Module::CPANfile");
is $app->exit_code, 0 or diag $app->stderr;
my $have = installed_version($lib, "Module-CPANfile");
ok $have, "Module::CPANfile installed";

# requires Module::CPANfile::Requirement => undef: the one in the lib satisfies it
$app->run("lib", "install", "-L", "lib", testdist($app, "DepWithoutVersion"));
is $app->exit_code, 0 or diag $app->stderr;
is installed_version($lib, "DepWithoutVersion"), "1.00";
ok module_file($lib, "DepWithoutVersion");
is installed_version($lib, "Module-CPANfile"), $have, "the requirement is left as it was";

# and in a fresh lib it's installed
$app->run("lib", "install", "-L", "lib2", "./DepWithoutVersion");
is $app->exit_code, 0 or diag $app->stderr;
is installed_version($app->dir->child("lib2"), "DepWithoutVersion"), "1.00";
ok module_file($app->dir->child("lib2"), "Module::CPANfile::Requirement"), "the requirement installed";

done_testing;
