use strict;
use Test::More;
use Copper::XT::Cpanm;
site_perl_required();

run "HTTP::Request::AsCGI";
like last_build_log, qr/Successfully/;

done_testing;

