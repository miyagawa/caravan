# caravan: two targets in the same dist build and install it once. From cpanminus's xt/dupe.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");

$app->run("lib", "install", "-L", "lib", "Email::Find", "Email::Find::addrspec");
is $app->exit_code, 0 or diag $app->stderr;
my @dists = grep /^Email-Find-/, keys %{ installed($lib) };
is scalar(@dists), 1, "one Email-Find installed" or diag "@dists";
ok module_file($lib, "Email::Find");
ok module_file($lib, "Email::Find::addrspec");
# the run's build.log: its timeline, where each step is once (a dist's own log has its too)
my @built = $app->run_dir->child("build.log")->slurp =~ /^Configuring (Email-Find-\S+)$/mg;
is scalar(@built), 1, "configured once" or diag "@built";

done_testing;
