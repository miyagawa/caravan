# Ported from Carton xt/cli/deployment.t
use strict;
use Test::More;
use Bead::Test::CLI 'carton';

{
    my $app = cli();
    $app->write_cpanfile(<<EOF);
requires 'Try::Tiny', '== 0.11';
EOF

    # bead: install --deployment is bead install --frozen --local
    $app->run("install", "--deployment");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/bead install --frozen installs cpanfile\.snapshot, and there's none here/;
    ok !$app->dir->child("local")->exists, "nothing is installed";

    $app->run("install");
    $app->clean_local;

    $app->run("install", "--deployment");
    is $app->exit_code, 0 or diag $app->stderr;
    ok $app->dir->child("local/lib/perl5/Try/Tiny.pm")->exists, "the snapshot's modules are copied into local/";
    $app->run("list");
    like $app->stdout, qr/^Try::Tiny \(0\.11\)$/m, "carton list is bead list";

    $app->run("exec", "perl", "-e", "use Try::Tiny 2;");
    like $app->stderr, qr/Try::Tiny.* version 0\.11/;

    # bead: carton bundle isn't kept; the message names bead package
    $app->run("bundle");
    is $app->exit_code, 2;
    like $app->stderr, qr/^bead carton: `carton bundle` isn't supported\. Use `bead package`\.$/m;
    ok !$app->dir->child("vendor")->exists, "and writes nothing";
}

done_testing;

