# Ported from Carton xt/cli/version.t
use strict;
use Test::More;

use Bead::Test::CLI 'carton';

my $app = cli();
$app->run("version");

# bead: carton vX.Y.Z (bead)
like $app->stdout, qr/^carton v\d+\.\d+/;

done_testing;

