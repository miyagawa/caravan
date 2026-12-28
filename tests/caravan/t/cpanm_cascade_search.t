# caravan: `-i DIR` is asked first, then CPAN for a module the index doesn't list; a module
# the index lists comes from it alone. From cpanminus's xt/cascade_search.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");
my $repo = cpan_index($app, "repo",
    "Hash::MultiValue 0.02 M/MI/MIYAGAWA/Hash-MultiValue-0.02.tar.gz",
    "TimeDate undef G/GB/GBARR/TimeDate-1.20.tar.gz",
    "URI::Escape 3.31 G/GA/GAAS/URI-1.60.tar.gz");
my $meta = sub { $lib->child("lib/perl5")->exists ? (glob "$lib/lib/perl5/*/.meta/Hash-MultiValue-*/install.json")[0] : undef };

$app->run("lib", "install", "-L", "lib", "-i", $repo, "Hash::MultiValue");
is $app->exit_code, 0 or diag $app->stderr;
is installed_version($lib, "Hash-MultiValue"), "0.02", "the index's release";
my $mtime = (stat $meta->())[9];

# satisfied: left alone
sleep 1;
$app->run("lib", "install", "-L", "lib", "-i", $repo, "Hash::MultiValue>=0.01");
is $app->exit_code, 0 or diag $app->stderr;
is installed_version($lib, "Hash-MultiValue"), "0.02", "still 0.02";
is +(stat $meta->())[9], $mtime, "not installed again";
like $app->stderr, qr/Hash::MultiValue is up to date/, "and says so";

# the index lists Hash::MultiValue at 0.02: a range above it fails, and CPAN isn't asked
# (cpanm's --cascade-search went on to CPAN and installed a newer release)
for my $flag ("-i", "--default-index") {
    $app->run("lib", "install", "-L", "lib", $flag, $repo, "Hash::MultiValue>=0.03");
    isnt $app->exit_code, 0, "$flag: the index's 0.02 doesn't satisfy >=0.03";
    like $app->stderr, qr/Hash::MultiValue 0\.02 on the index \S+ doesn't satisfy 0\.03/ or diag $app->stderr;
    is installed_version($lib, "Hash-MultiValue"), "0.02", "$flag: nothing newer from CPAN";
}

# a module the index doesn't list: not found with the index alone, from CPAN after it
$app->run("lib", "install", "-L", "lib", "--default-index", $repo, "Try::Tiny");
isnt $app->exit_code, 0, "--default-index: only the index";
like $app->stderr, qr/Couldn't find .*Try::Tiny/ or diag $app->stderr;
ok !installed_version($lib, "Try-Tiny"), "not installed";

$app->run("lib", "install", "-L", "lib", "-i", $repo, "Try::Tiny");
is $app->exit_code, 0, "-i: CPAN after the index" or diag $app->stderr;
ok installed_version($lib, "Try-Tiny"), "Try-Tiny is installed";
like installed($lib)->{"Try-Tiny-" . installed_version($lib, "Try-Tiny")}{pathname}, qr{^E/ET/ETHER/Try-Tiny-}, "from CPAN";

done_testing;
