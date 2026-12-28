# caravan: a Bundle:: module's CONTENTS are its requirements. From cpanminus's xt/bundle.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
# ported: --scandeps becomes a dry run
$app->run_ok("lib", "install", "-L", "lib", "-n", "Bundle::DBI");
like $app->stdout, qr/^DBI-\S+ \(/m, "Bundle::DBI is in DBI";
like $app->stdout, qr/^  DBD-Multiplex-/m, "DBD::Multiplex, from the bundle's CONTENTS";

done_testing;
