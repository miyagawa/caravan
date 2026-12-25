# Ported from Carton xt/cli/no_cpanfile.t
use strict;
use Test::More;
use Bead::Test::CLI 'carton';

{
    my $app = cli();
    $app->run("install");
    like $app->stderr, qr/Can't locate cpanfile/;
    is $app->exit_code, 255;
}

done_testing;

