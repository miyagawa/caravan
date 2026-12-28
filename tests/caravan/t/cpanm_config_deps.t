# caravan: a git repository (git+https://...#ref) whose Build.PL needs configure
# requirements that aren't core: they're installed before it's configured. From
# cpanminus's xt/config_deps.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");
my $repo = "https://github.com/kazeburo/CPAN-Test-Dummy-ConfigDeps.git";
$app->run_ok("lib", "install", "-L", "lib", "-v", "git+$repo#master");
# ported: "Checking if you have Module::CPANfile" becomes its configure requirement,
# found and built before the dist is configured
like $app->stderr, qr/Found dependencies: .*Module::CPANfile/, "Module::CPANfile is a configure requirement";
like $app->stderr, qr/Built Module-CPANfile-.*Configuring CPAN-Test-Dummy-ConfigDeps-0\.01 \.\.\. OK/s,
  "built before the dist is configured";
my $data = installed($lib)->{"CPAN-Test-Dummy-ConfigDeps-0.01"};
ok $data, "CPAN-Test-Dummy-ConfigDeps-0.01 installed";
ok exists $data->{configure_requires}{"Module::CPANfile"}, "its configure requirements include Module::CPANfile";
is $data->{git}, $repo, "from the repository";
ok module_file($lib, "CPAN::Test::Dummy::ConfigDeps");

done_testing;
