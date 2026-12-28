# caravan version prints what caravan --version prints, and takes no arguments
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
$app->run_ok("--version");
my $want = $app->stdout;
like $want, qr/^caravan \d+\.\d+\.\d+\n\z/, "caravan --version";
$app->run_ok("version");
is $app->stdout, $want, "caravan version prints the same";
$app->run("version", "--foo");
is $app->exit_code, 2, "an argument is a usage error";
done_testing;
