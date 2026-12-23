# Ported from Carton xt/cli/version.t
use strict;
use Test::More;

use Copper::XT::CLI 'carton';

my $app = cli();
$app->run("version");

# copper: carton vX.Y.Z (copper)
like $app->stdout, qr/^carton v\d+\.\d+/;

done_testing;

