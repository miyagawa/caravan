use strict;
use Copper::XT::Cpanm;
site_perl_required();
use Test::More;

run '--build-timeout', 5, 'Mail::Sender';
like last_build_log, qr/installed Mail-Sender/;

done_testing;
