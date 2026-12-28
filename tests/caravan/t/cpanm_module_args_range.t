# caravan: version ranges as targets ('Foo>=1,<2', with != and v-strings), an exact version
# a newer release still has, and a range nothing satisfies. From cpanminus's
# xt/module_args_range.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();

# ported: cpanm installed TimeDate-1.20, then the newest release with Date::Format 2.24;
# the newest that has it now is later, and any release whose Date::Format is 2.24 does
$app->run_ok("lib", "install", "-L", "date", "Date::Format\@2.24");
my($timedate) = grep /^TimeDate-/, keys %{ installed($app->dir->child("date")) };
ok $timedate, "installed TimeDate";
is $timedate && installed($app->dir->child("date"))->{$timedate}{provides}{"Date::Format"}{version}, "2.24",
  "its Date::Format is 2.24";

# range for v-strings
my $fork = $app->dir->child("fork");
$app->run_ok("lib", "install", "-L", "fork", "App::ForkProve>=v0.4.0,<v0.5.0");
my($forkprove) = grep /^forkprove-/, keys %{ installed($fork) };
like $forkprove, qr/^forkprove-v0\.4\./, "installed forkprove-v0.4.x";

my $lib = $app->dir->child("lib");
$app->run_ok("lib", "install", "-L", "lib", "Try::Tiny<0.12");
is installed_version($lib, "Try-Tiny"), "0.11", "installed Try-Tiny-0.11";

# ported: cpanm's harness added --reinstall; cpanm installs the newest release in the
# range even when the installed one satisfies it, and so does caravan
$app->run_ok("lib", "install", "-L", "lib", "Try::Tiny>=0.08");
my $latest = installed_version($lib, "Try-Tiny");
ok $latest && $latest > 0.11, "installed Try-Tiny $latest, not left at 0.11";
ok !installed($lib)->{"Try-Tiny-0.11"}, "0.11 replaced";

$app->run_ok("lib", "install", "-L", "lib", "Try::Tiny"); # pull latest from CPAN
is installed_version($lib, "Try-Tiny"), $latest;

$app->run_ok("lib", "install", "-L", "lib", "Try::Tiny<0.08,!=0.07");
is installed_version($lib, "Try-Tiny"), "0.06", "installed Try-Tiny-0.06";

$app->run_fails("lib", "install", "-L", "lib", "Try::Tiny>0.06,<0.08,!=0.07");
like $app->stderr, qr/doesn't satisfy > 0\.06, < 0\.08, != 0\.07/;
is installed_version($lib, "Try-Tiny"), "0.06", "left at 0.06";

$app->run_ok("lib", "install", "-L", "lib", "Try::Tiny");
is installed_version($lib, "Try-Tiny"), $latest;

done_testing;
