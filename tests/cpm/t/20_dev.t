use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;
use Bead::Test::Cpm;
use Path::Tiny;

my ($r, $cpanfile);

$r = cpm_install
    'CPAN::Test::Dummy::Perl5::DevRelease',
    'CPAN::Test::Dummy::Perl5::DevRelease2';
ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-DevRelease-0\.001$/); # ported: was a cpm log match
ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-DevRelease2-0\.001$/); # ported: was a cpm log match

$r = cpm_install
    'CPAN::Test::Dummy::Perl5::DevRelease@dev',
    'CPAN::Test::Dummy::Perl5::DevRelease2';
ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-DevRelease-0\.002(?:-TRIAL)?$/); # ported: was a cpm log match
ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-DevRelease2-0\.001$/); # ported: was a cpm log match

$r = cpm_install "--dev",
    'CPAN::Test::Dummy::Perl5::DevRelease',
    'CPAN::Test::Dummy::Perl5::DevRelease2';
ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-DevRelease-0\.002(?:-TRIAL)?$/); # ported: was a cpm log match
ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-DevRelease2-0\.002(?:-TRIAL)?$/); # ported: was a cpm log match

$cpanfile = Path::Tiny->tempfile;
$cpanfile->spew(<<'___');
requires 'CPAN::Test::Dummy::Perl5::DevRelease';
requires 'CPAN::Test::Dummy::Perl5::DevRelease2';
___
$r = cpm_install "--cpanfile", "$cpanfile";
ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-DevRelease-0\.001$/); # ported: was a cpm log match
ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-DevRelease2-0\.001$/); # ported: was a cpm log match

$cpanfile = Path::Tiny->tempfile;
$cpanfile->spew(<<'___');
requires 'CPAN::Test::Dummy::Perl5::DevRelease', dev => 1;
requires 'CPAN::Test::Dummy::Perl5::DevRelease2';
___
$r = cpm_install "--cpanfile", "$cpanfile";
ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-DevRelease-0\.002(?:-TRIAL)?$/); # ported: was a cpm log match
ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-DevRelease2-0\.001$/); # ported: was a cpm log match

$cpanfile = Path::Tiny->tempfile;
$cpanfile->spew(<<'___');
requires 'CPAN::Test::Dummy::Perl5::DevRelease';
requires 'CPAN::Test::Dummy::Perl5::DevRelease2';
___
$r = cpm_install "--dev", "--cpanfile", "$cpanfile";
ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-DevRelease-0\.002(?:-TRIAL)?$/); # ported: was a cpm log match
ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-DevRelease2-0\.002(?:-TRIAL)?$/); # ported: was a cpm log match

done_testing;
