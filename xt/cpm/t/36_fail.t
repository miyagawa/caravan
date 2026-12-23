use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use File::Spec;
use Test::More;

use Copper::XT::Cpm;

with_same_local {
    cpm_install 'Module::Build';
    my $r = cpm_install '--test', 'CPAN::Test::Dummy::Perl5::Build::DepeFails';
    isnt $r->exit, 0;
    # ported: cpm names the direct cause at the end of its log; copper names the failed
    # dependency and prints the end of its build log
    like $r->err, qr/Installing CPAN::Test::Dummy::Perl5::Build::Fails failed/;
    like $r->err, qr/Building and testing CPAN-Test-Dummy-Perl5-Build-Fails-\d\S* failed/;
};

with_same_local {
    cpm_install 'Module::Build';
    my $r = cpm_install '--test', 'Data::Section::Simple', 'CPAN::Test::Dummy::Perl5::Build::DepeFails';
    isnt $r->exit, 0;
    ok -f File::Spec->catfile($r->local, qw(lib perl5 Data Section Simple.pm));
    like $r->err, qr/Installed 1 distribution/; # ported: was cpm's summary
};

with_same_local {
    cpm_install 'Module::Build';
    my $r = cpm_install '--test', '--final-install=all', 'Data::Section::Simple', 'CPAN::Test::Dummy::Perl5::Build::DepeFails';
    isnt $r->exit, 0;
    ok -f File::Spec->catfile($r->local, qw(lib perl5 Data Section Simple.pm));
    ok -f File::Spec->catfile($r->local, qw(lib perl5 Test Requires.pm));
    like $r->err, qr/Installed 2 distributions/; # ported: was cpm's summary
};

done_testing;
