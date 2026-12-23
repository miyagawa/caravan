use strict;
use Test::More;
use Copper::XT::Cpanm;
site_perl_required();

run "--test-only", "Hash::MultiValue";
like last_build_log, qr/Successfully tested Hash-MultiValue/;

done_testing;

