use strict;
use Test::More;
use Bead::Test::Cpanm;
site_perl_required();

run "CPAN::Test::Dummy::Perl5::Make";
run "--skip-installed", "CPAN::Test::Dummy::Perl5::Make";

like last_build_log, qr/CPAN::Test::Dummy::Perl5::Make is up to date\. \(1\.05\)/;

run "CPAN::Test::Dummy::Perl5::Make";
like last_build_log, qr/reinstalled/;

done_testing;

