# caravan: a dependency whose tests fail stops the dist that needs it ("Bailing out"), with
# -t, and nothing is installed. From cpanminus's xt/bailout.t.
use strict;
use Caravan::Test;
BEGIN { Caravan::Test::site_perl_required("configures a Module::Install dist that ships no inc/") }
use Test::More;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");
# Module::Build, which the failing dependency configures with, is built first without its
# (slow) tests, as the original's perl already had it
$app->run_ok("lib", "install", "-L", "mb", "Module::Build");
$app->run("lib", "install", "-L", "lib", "-t", testdist($app, "TestDist-DepFail"));
isnt $app->exit_code, 0, "the install fails";
like $app->stderr, qr/^! CPAN::Test::Dummy::Perl5::Build::Fails's tests failed\./m, "the dependency's tests failed";
like $app->stderr, qr/^! Bailing out the installation for TestDist-DepFail-0\.1\.$/m, "so the dist that needs it bails out";
like $app->build_log, qr/Bailing out/;
unlike $app->build_log, qr/^Building (?:and testing )?TestDist-DepFail/m, "and isn't built";
is installed_version($lib, "TestDist-DepFail"), undef, "it isn't installed";
is installed_version($lib, "CPAN-Test-Dummy-Perl5-Build-Fails"), undef, "nor the failed dependency";

done_testing;
