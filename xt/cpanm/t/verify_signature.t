use strict;
use Copper::XT::Cpanm;
site_perl_required();
use Test::More;

# pinned: Module-Signature 0.94+ no longer ships a SIGNATURE file
run "--reinstall", "--verify", "TIMLEGGE/Module-Signature-0.93.tar.gz";
like last_build_log, qr/Verifying the SIGNATURE/;
like last_build_log, qr/Verified OK/;

done_testing;
