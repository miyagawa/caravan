# caravan: Test::Simple's own tests pass under -t on a perl older than 5.17 (its exit.t runs
# `$^X -I../t/lib`). From cpanminus's xt/test_more.t, which skipped on perl >= 5.17: this
# runs with such a perl from plenv (CARAVAN_TEST_PERL_516 overrides) when there is one.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $perl = $] < 5.017 ? $^X : $ENV{CARAVAN_TEST_PERL_516} || do {
    my $root = $ENV{PLENV_ROOT} || "$ENV{HOME}/.plenv";
    my ($p) = sort { $b cmp $a } grep -x, glob "$root/versions/5.1{2,4,6}.*/bin/perl";
    $p;
};
plan skip_all => "needs a perl older than 5.17 (set CARAVAN_TEST_PERL_516)" unless $perl;

my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");

local $ENV{TEST} = 1;
$app->run("lib", "install", "--perl", $perl, "-t", "-L", "lib", "--reinstall", "Test::Simple");
is $app->exit_code, 0 or diag $app->stderr;
like $app->build_log, qr/^Result: PASS$/m, "its tests ran and passed";
like $app->build_log, qr{^t/Legacy/exit\.t \.+ ok$}m, "exit.t among them";
ok installed_version($lib, "Test-Simple"), "Test-Simple installed";
ok module_file($lib, "Test::More");

done_testing;
