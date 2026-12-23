use strict;
use Test::More;
use Copper::XT::Cpanm;
site_perl_required();

run "Email::Find", "Email::Find::addrspec";
like last_build_log, qr/Already tried Email-Find/;

done_testing;

