use strict;
use Test::More;
use Bead::Test::Cpanm;
site_perl_required();

run "Perl6::Str~v0.0.4";
like last_build_log, qr/installed Perl6-Str-v0\.0\./;

done_testing;
