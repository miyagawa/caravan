use strict;
use Copper::XT::Cpanm;
site_perl_required();
use Test::More;

run "--reinstall", "--verify", "URI";
like last_build_log, qr/Fetching.*CHECKSUMS/;
like last_build_log, qr/Checksum.*Verified/;

done_testing;
