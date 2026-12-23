use strict;
use Test::More;
use Copper::XT::Cpanm;

run_L "https://github.com/miyagawa/Hash-MultiValue/archive/master.tar.gz";
like last_build_log, qr/installed Hash-MultiValue-/;

done_testing;
