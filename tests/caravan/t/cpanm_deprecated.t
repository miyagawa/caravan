# caravan: a Task that requires modules removed from core (Class::ISA, gone in 5.12) installs
# them into the lib. From cpanminus's xt/deprecated.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

plan skip_all => "needs 5.12" unless $] >= 5.012;

my $app = cli();
my $lib = $app->dir->child("lib");

$app->run("lib", "install", "-L", "lib", "Task::Deprecations::5_12");
is $app->exit_code, 0 or diag $app->stderr;
ok installed_version($lib, "Class-ISA"), "Class-ISA installed";
ok module_file($lib, "Class::ISA");

done_testing;
