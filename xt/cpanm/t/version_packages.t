use strict;
use Test::More;
use Copper::XT::Cpanm;
site_perl_required();

run "XML::SAX";
run "XML::SAX::ParserFactory";

like last_build_log, qr/Successfully reinstalled/;

done_testing;


