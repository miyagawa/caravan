# caravan: a dist that recommends a newer perl than the one it installs for still installs:
# only a perl it requires counts, with --with-recommends too. From cpanminus's
# xt/perl_recommends.t, whose Text::CSV_XS recommended perl 5.016 then (1.12 recommends
# 5.020001; today's release recommends no perl): that runs with a perl older than 5.20 from
# plenv (CARAVAN_TEST_PERL_516 overrides) when there is one, and a dist of our own recommends
# perl 5.999.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");

$app->path("RecPerl/Makefile.PL")->spew(<<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => 'RecPerl', VERSION => '0.01');
PL
$app->path("RecPerl/RecPerl.pm")->spew("package RecPerl;\nour \$VERSION = '0.01';\n1;\n");
$app->path("RecPerl/META.json")->spew(<<'JSON');
{"abstract":"recommends a perl that doesn't exist","author":["caravan"],"dynamic_config":0,
 "generated_by":"hand","license":["perl_5"],"meta-spec":{"version":2},"name":"RecPerl",
 "release_status":"stable","version":"0.01",
 "prereqs":{"runtime":{"requires":{"perl":"5.006"},"recommends":{"perl":"5.999"}}}}
JSON

for my $opt ([], ["--with-recommends"]) {
    $app->run("lib", "install", @$opt, "-L", "lib", "./RecPerl");
    is $app->exit_code, 0, "@$opt" || "without --with-recommends" or diag $app->stderr;
    unlike $app->stderr, qr/5\.999/, "no complaint about the recommended perl";
    is installed_version($lib, "RecPerl"), "0.01";
}

my $perl = $ENV{CARAVAN_TEST_PERL_516} || do {
    my $root = $ENV{PLENV_ROOT} || "$ENV{HOME}/.plenv";
    my ($p) = sort { $b cmp $a } grep -x, glob "$root/versions/5.1{2,4,6,8}.*/bin/perl";
    $p;
};
SKIP: {
    skip "needs a perl older than 5.20 (set CARAVAN_TEST_PERL_516)", 4 unless $perl;
    $app->run("lib", "install", "--perl", $perl, "-L", "oldlib", "https://backpan.perl.org/authors/id/H/HM/HMBRAND/Text-CSV_XS-1.12.tgz");
    is $app->exit_code, 0, "Text::CSV_XS 1.12 on $perl" or diag $app->stderr;
    unlike $app->stderr, qr/5\.020/, "no complaint about the recommended perl";
    ok installed($app->dir->child("oldlib"))->{"Text-CSV_XS-1.12"}, "Text-CSV_XS-1.12 installed";
    ok module_file($app->dir->child("oldlib"), "Text::CSV_XS");
}

done_testing;
