use strict;
use Bead::Test::Cpanm;
use Test::More;

my($out, $err) = run_L("--scandeps", "Bundle::DBI");
like $out, qr/DBD-Multiplex/;

done_testing;
