use strict;
use Test::More;
use Copper::XT::Cpanm;
site_perl_required();

run "Test::Pod";
like last_build_log, qr/installed Test-Pod/;

done_testing;

