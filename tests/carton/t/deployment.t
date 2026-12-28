# Ported from Carton xt/cli/deployment.t
use strict;
use Test::More;
use Caravan::Test::CLI 'carton';

{
    my $app = cli();
    $app->write_cpanfile(<<EOF);
requires 'Try::Tiny', '== 0.11';
EOF

    # caravan: install --deployment is caravan install --frozen --local
    $app->run("install", "--deployment");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/caravan install --frozen installs cpanfile\.snapshot, and there's none here/;
    ok !$app->dir->child("local")->exists, "nothing is installed";

    $app->run("install");
    $app->clean_local;

    $app->run("install", "--deployment");
    is $app->exit_code, 0 or diag $app->stderr;
    ok $app->dir->child("local/lib/perl5/Try/Tiny.pm")->exists, "the snapshot's modules are copied into local/";
    $app->run("list");
    like $app->stdout, qr/^Try::Tiny \(0\.11\)$/m, "carton list is caravan list";

    $app->run("exec", "perl", "-e", "use Try::Tiny 2;");
    like $app->stderr, qr/Try::Tiny.* version 0\.11/;

    # caravan: carton bundle is caravan package
    $app->run("bundle");
    is $app->exit_code, 0 or diag $app->stderr;
    ok $app->dir->child("vendor/cache/modules/02packages.details.txt.gz")->exists, "carton bundle writes vendor/cache with an index";

    # caravan: carton update isn't kept; the message names caravan update
    $app->run("update");
    is $app->exit_code, 2;
    like $app->stderr, qr/^caravan carton: `carton update` isn't supported; .* Run `caravan update \[MODULE\]`\.$/m;
}

done_testing;

