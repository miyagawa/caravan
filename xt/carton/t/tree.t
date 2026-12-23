# Ported from Carton xt/cli/tree.t
use strict;
use Test::More;
use Copper::XT::CLI 'carton';

{
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'HTML::Parser';
EOF

    $app->run("install");
    $app->run("tree");

    is $app->exit_code, 0;
    like $app->stdout, qr/^HTML::Parser \(HTML-Parser-/m;
    like $app->stdout, qr/^ HTML::Tagset \(HTML-Tagset-/m;
}

done_testing;



