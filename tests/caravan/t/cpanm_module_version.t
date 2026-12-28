# caravan: a release whose file name has a letter after the version (Log-Tiny-0.9b) records
# its module's version, 0.9. From cpanminus's xt/module_version.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");
$app->run_ok("lib", "install", "-L", "lib", "dist:JMADLER/Log-Tiny-0.9b.tar.gz");
my $data = installed($lib)->{"Log-Tiny-0.9b"};
is $data->{name}, "Log::Tiny";
is $data->{version}, '0.9';
ok module_file($lib, "Log::Tiny"), "Log/Tiny.pm in the lib";

done_testing;
