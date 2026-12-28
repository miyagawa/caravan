# caravan: -L installs a module with all its non-core dependencies. From cpanminus's
# xt/self-contained.t (--self-contained -l DIR).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");
$app->run("lib", "install", "-L", "lib", "URI::Find");
is $app->exit_code, 0 or diag $app->stderr;
ok module_file($lib, "URI::Find"), "URI::Find";
ok module_file($lib, "URI"), "and its dependency URI";
ok installed_version($lib, "URI"), "installed with a record";

done_testing;
