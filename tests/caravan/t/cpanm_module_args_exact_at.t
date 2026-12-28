# caravan: `Foo@VERSION` is an exact version: from an index, from CPAN's history (BackPAN),
# a TRIAL release by its version. From cpanminus's xt/module_args_exact_at.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();

{
    # cpanminus's xt/mirror.txt
    my $repo = cpan_index($app, "repo",
        "Hash::MultiValue 0.02 M/MI/MIYAGAWA/Hash-MultiValue-0.02.tar.gz",
        "TimeDate undef G/GB/GBARR/TimeDate-1.20.tar.gz",
        "URI::Escape 3.31 G/GA/GAAS/URI-1.60.tar.gz");
    my $lib = $app->dir->child("mirror");

    $app->run_fails("lib", "install", "-L", "mirror", "-i", $repo, "Hash::MultiValue\@0.01");
    like $app->stderr, qr/Hash::MultiValue 0\.02 on the index .* doesn't satisfy == 0\.01/;
    ok !installed_version($lib, "Hash-MultiValue"), "nothing installed";

    $app->run_ok("lib", "install", "-L", "mirror", "-i", $repo, "Hash::MultiValue\@0.02");
    is installed_version($lib, "Hash-MultiValue"), "0.02", "installed Hash-MultiValue-0.02";
    is installed($lib)->{"Hash-MultiValue-0.02"}{pathname}, "M/MI/MIYAGAWA/Hash-MultiValue-0.02.tar.gz";
}

{
    # historical releases
    my $lib = $app->dir->child("lib");

    # ported: --mirror-only (cpanm's 02packages from www.cpan.org) is --default-index: it
    # lists only the latest release
    $app->run_fails("lib", "install", "-L", "lib", "--default-index", "https://www.cpan.org/", "Try::Tiny\@0.10");
    like $app->stderr, qr/Found Try::Tiny \S+ which doesn't satisfy == 0\.10/;
    ok !installed_version($lib, "Try-Tiny"), "nothing installed";

    $app->run_ok("lib", "install", "-L", "lib", "Try::Tiny"); # pull latest from CPAN
    my $latest = installed_version($lib, "Try-Tiny");
    ok $latest && $latest > 0.11, "the latest Try::Tiny";

    # ported: --skip-installed is the default; an installed newer version doesn't satisfy
    # == 0.11, so 0.11 is fetched from CPAN's history and installed
    $app->run_ok("lib", "install", "-L", "lib", "Try::Tiny\@0.11");
    is installed_version($lib, "Try-Tiny"), "0.11", "installed Try-Tiny-0.11";
    ok !installed($lib)->{"Try-Tiny-$latest"}, "in place of $latest";

    $app->run_ok("lib", "install", "-L", "carmel", "Carmel\@v0.1.22");
    my($carmel) = grep /^Carmel-/, keys %{ installed($app->dir->child("carmel")) };
    like $carmel && installed($app->dir->child("carmel"))->{$carmel}{pathname}, qr{/Carmel-v0\.1\.22-TRIAL\.tar\.gz$},
      'should work with TRIAL release';
}

done_testing;
