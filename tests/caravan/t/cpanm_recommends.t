# caravan: --with-recommends and --with-suggests add the targets' recommended and suggested
# modules; a recommended module that fails doesn't stop the target. From cpanminus's
# xt/recommends.t. Its --without-recommends, --with-develop and --without-develop steps
# are dropped (declined: caravan lib install has no such options).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $dir = $app->dir;
my $dist = testdist($app, "TestDist-Recommend");

# as the original did ("slow test"): the build tools come first, without their tests, so the
# -t install below reuses their builds
$app->run_ok("lib", "install", "-L", "tools", "Module::Build", "Module::Build::Tiny");

# with tests: the test phase's recommends too. TestDist-Recommend's own test fails, and
# so do CPAN::Test::Dummy::Perl5::Build::Fails's.
{
    $app->run("lib", "install", "-L", "tested", "-t", "--with-recommends", $dist);
    isnt $app->exit_code, 0, "TestDist-Recommend's failing test fails the install";
    my $log = $app->build_log;
    like $log, qr/^Checking if you have CPAN::Test::Dummy::Perl5::Build 0 /m, "a runtime recommends";
    like $log, qr/^Checking if you have CPAN::Test::Dummy::Perl5::Build::Fails 0 /m, "another";
    like $log, qr/^Checking if you have Test::Requires /m, "a test recommends";
    unlike $log, qr/Checking if you have Hash::MultiValue/, "not a suggests";
    like $app->stderr, qr/^! CPAN::Test::Dummy::Perl5::Build::Fails's tests failed\./m, "::Build::Fails failed";
    like $log, qr/^Building and testing TestDist-Recommend-0\.01$/m, "TestDist-Recommend is built anyway";
    like $app->stderr, qr/^! \Q$dist\E's tests failed\./m, "and its own test is what fails";
    unlike $app->stderr, qr/Bailing out/, "not a bail-out";
}

{
    my $lib = $dir->child("rec");
    $app->run("lib", "install", "-L", "rec", "--with-recommends", $dist);
    is $app->exit_code, 0 or diag $app->stderr;
    unlike $app->build_log, qr/Checking if you have Test::Requires/, "no tests: no test recommends";
    ok installed_version($lib, "TestDist-Recommend"), "TestDist-Recommend is installed";
    ok installed_version($lib, "CPAN-Test-Dummy-Perl5-Build"), "with its recommends";
    ok installed_version($lib, "CPAN-Test-Dummy-Perl5-Build-Fails"), "both (its tests don't run)";
    is installed_version($lib, "Test-Requires"), undef, "not the test recommends";
    is installed_version($lib, "Hash-MultiValue"), undef, "nor the suggests";
}

{
    my $lib = $dir->child("sug");
    $app->run("lib", "install", "-L", "sug", "--with-suggests", $dist);
    is $app->exit_code, 0 or diag $app->stderr;
    unlike $app->build_log, qr/Checking if you have CPAN::Test::Dummy::Perl5::Build /, "--with-suggests alone: no recommends";
    like $app->build_log, qr/^Checking if you have Hash::MultiValue /m, "the suggests";
    ok installed_version($lib, "TestDist-Recommend"), "TestDist-Recommend is installed";
    ok installed_version($lib, "Hash-MultiValue"), "with its suggests";
    is installed_version($lib, "CPAN-Test-Dummy-Perl5-Build"), undef, "not its recommends";
}

done_testing;
