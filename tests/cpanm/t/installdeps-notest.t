use strict;
use Test::More;
use Bead::Test::Cpanm;
site_perl_required();

run "--installdeps", "./testdist/Test-META";
like last_build_log, qr/if you have Test::NoWarnings/;

done_testing;
