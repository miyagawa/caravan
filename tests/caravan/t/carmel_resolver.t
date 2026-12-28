# caravan: `caravan list` and `caravan info` resolve the cpanfile against the builds, failing
# before the first install and when no build fits a changed requirement, and install
# reuses a build that fits. From Carmel's t/resolver.t (its `carmel find` step is
# declined: the build cache is checked directly).
use strict;
use Test::More;
use Config;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'caravan install' => sub {
    my $app = cli(clean => 1);
    my $builds = $app->dir->child(".state/caravan-home/builds/$Config{version}-$Config{archname}");
    my $try_tiny_builds = sub { my @b = glob "$builds/*/Try-Tiny-*"; scalar @b };

    $app->write_cpanfile(<<EOF);
requires 'Try::Tiny';
EOF
    $app->run_fails("list");
    like $app->stderr, qr/can't find an artifact for Try::Tiny => 0$/m;
    like $app->stderr, qr/run `caravan install` first/;

    $app->run_ok("install");
    $app->run_ok("list");
    like $app->stdout, qr/^Try::Tiny \(/m or diag $app->stderr;

    $app->write_cpanfile(<<EOF);
requires 'Try::Tiny', '< 0.22';
EOF
    $app->run_fails("list");
    like $app->stderr, qr/can't find an artifact for Try::Tiny => < 0\.22$/m;

    $app->run_ok("install");
    $app->run_ok("info", "Try::Tiny");
    like $app->stdout, qr/\ATry::Tiny 0\.21\n/ or diag $app->stderr;
    like $app->stdout, qr/^build: +\S*\/Try-Tiny-0\.21$/m;

    # ported: `carmel find Try::Tiny` listed both builds; caravan has no find
    is $try_tiny_builds->(), 2, "two builds of Try::Tiny";

    $app->write_cpanfile(<<EOF);
requires 'Try::Tiny', '0.22';
EOF
    $app->run_ok("install");
    like $app->stderr, qr/\(all reused\)/, "the newer build is reused";
    like $app->stderr, qr/^ ~ Try-Tiny 0\.21 -> 0\.\d+$/m;
    is $try_tiny_builds->(), 2, "nothing new built";

    $app->run_ok("info", "Try::Tiny");
    like $app->stdout, qr/^build: +\S*\/Try-Tiny-0\.\d+$/m or diag $app->stderr;
    unlike $app->stdout, qr/Try-Tiny-0\.21/;
};

done_testing;
