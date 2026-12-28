# Ported from Carton xt/cli/deployment.t
use strict;
use Test::More;
use Bead::Test::CLI 'carton';

{
    my $app = cli();
    $app->write_cpanfile(<<EOF);
requires 'Try::Tiny', '== 0.11';
EOF

    $app->run("install", "--deployment");
    like $app->stderr, qr/deployment requires cpanfile\.snapshot/;

    $app->run("install");
    $app->clean_local;

    $app->run("install", "--deployment");
    $app->run("list");
    like $app->stdout, qr/Try-Tiny-0\.11/;

    $app->run("exec", "perl", "-e", "use Try::Tiny 2;");
    like $app->stderr, qr/Try::Tiny.* version 0\.11/;

    # bead: carton bundle's index names Carton as its writer, as Carton::Index does (from
    # Carton's xt/cli/bundle.t)
    $app->run("bundle");
    is $app->exit_code, 0 or diag $app->stderr;
    ok -f $app->dir->child("vendor/cache/authors/id/D/DO/DOY/Try-Tiny-0.11.tar.gz"), "carton bundle writes vendor/cache";
    my $index = `gzip -dc @{[ $app->dir ]}/vendor/cache/modules/02packages.details.txt.gz`;
    like $index, qr/^Written-By:\s+Carton v/m, "and its index is written by Carton";
}

done_testing;

