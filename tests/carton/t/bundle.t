# Ported from Carton xt/cli/bundle.t
use strict;
use Test::More;
use Bead::Test::CLI 'carton';

{
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Try::Tiny', '== 0.12';
EOF

    $app->run("install");
    $app->run("bundle");

    ok -f ($app->dir . "/vendor/cache/authors/id/D/DO/DOY/Try-Tiny-0.12.tar.gz");

    # Carton::Index names Carton as the writer
    my $index = `gzip -dc @{[ $app->dir ]}/vendor/cache/modules/02packages.details.txt.gz`;
    like $index, qr/^Written-By:\s+Carton v/m;
}

done_testing;

