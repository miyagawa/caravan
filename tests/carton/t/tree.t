# Ported from Carton xt/cli/tree.t
use strict;
use Test::More;
use Caravan::Test::CLI 'carton';

{
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'HTML::Parser';
EOF

    $app->run("install");
    $app->run("tree");

    is $app->exit_code, 0;
    # caravan: carton tree is caravan tree, which names each module with its version
    like $app->stdout, qr/^HTML::Parser \([\d.]+\)$/m;
    like $app->stdout, qr/^ HTML::Tagset \([\d.]+\)$/m;
}

done_testing;



