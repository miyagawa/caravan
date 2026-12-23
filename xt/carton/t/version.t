use strict;
use Test::More;

use Copper::XT::CLI 'carton';

my $app = cli();
$app->run("version");

# ported: the original compared with $Carton::VERSION loaded in-process
like $app->stdout, qr/^carton v?\d+\.\d+/m;

done_testing;

