# caravan: a Module::Build dist installs, configured with its Build.PL. From cpanminus's
# xt/module_build_dists.t, whose Test::Pod was a Module::Build dist then; 1.48 is the last
# of those (1.52 has only a Makefile.PL).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");

$app->run("lib", "install", "-L", "lib", "dist:DWHEELER/Test-Pod-1.48.tar.gz");
is $app->exit_code, 0 or diag $app->stderr;
is installed_version($lib, "Test-Pod"), "1.48";
ok module_file($lib, "Test::Pod");
my ($build) = glob $app->dir->child(".caravan-home/builds/*/DWHEELER/Test-Pod-1.48");
ok $build && -e "$build/Build", "configured with Build.PL";

done_testing;
