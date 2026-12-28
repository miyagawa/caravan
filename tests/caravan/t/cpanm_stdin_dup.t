# caravan: a dist whose tests dup STDIN (HTTP::Request::AsCGI) builds, tests and installs.
# From cpanminus's xt/stdin_dup.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");

# its dependencies come first, without their tests, as the original's perl had them: the -t
# install reuses their builds and tests only HTTP-Request-AsCGI
$app->run_ok("lib", "install", "-L", "deps", "Class::Accessor", "HTTP::Message", "URI");
$app->run("lib", "install", "-t", "-L", "lib", "HTTP::Request::AsCGI");
is $app->exit_code, 0 or diag $app->stderr;
ok installed_version($lib, "HTTP-Request-AsCGI"), "HTTP-Request-AsCGI installed";
ok module_file($lib, "HTTP::Request::AsCGI");
like $app->build_log, qr/^Building and testing HTTP-Request-AsCGI-/m, "its tests ran (and passed: -t fails the install otherwise)";

done_testing;
