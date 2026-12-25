use strict;
use Test::More;
use Bead::Test::Cpanm;
site_perl_required();

$ENV{TEST} = 1;
run "./testdist/TestDist-DepFail/";
like last_build_log, qr/Bailing out/;

chdir "testdist/TestDist-DepFail";
system "make distclean";

done_testing;

