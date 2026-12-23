use strict;
use Test::More;
use Copper::XT::Cpanm;
site_perl_required();

$ENV{TEST} = 1;

run "./testdist/TestFail/";
like last_build_log, qr/Installing .* failed/;

run "-f", "./testdist/TestFail/";
like last_build_log, qr/failed but installing/;

chdir "testdist/TestFail";
system "make distclean";

done_testing;

