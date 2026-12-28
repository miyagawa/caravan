# caravan: a dist whose requirement on perl this perl doesn't meet (MIN_PERL_VERSION, or a
# range in META) fails, naming perl, and installs nothing. From cpanminus's
# xt/perl-requires.t, which ran with --test-only (declined); the requirement check is the
# same for an install.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");

for my $name ("Requires-Perl", "Requires-Perl2") {
    $app->run("lib", "install", "-L", "lib", testdist($app, $name));
    isnt $app->exit_code, 0, "$name fails";
    like $app->stderr, qr/failed: perl$/m, "naming perl as what's missing" or diag $app->stderr;
    like $app->stderr, qr/Bailing out/;
    ok !installed_version($lib, $name), "$name not installed";
    ok !module_file($lib, join "::", split /-/, $name), "nor its module";
}

done_testing;
