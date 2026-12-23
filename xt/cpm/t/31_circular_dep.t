use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;
use Copper::XT::Cpm;

my $r = cpm_install 'CPAN::Test::Dummy::Perl5::Make::CircDepeOne', 'File::pushd';
isnt $r->exit, 0;
ok $r->installed_like(qr/^File-pushd-[^\|]+$/); # ported: was a cpm log match
like $r->err, qr/FAIL install CPAN-Test-Dummy-Perl5-Make-CircDepeOne/;
like $r->err, qr/FAIL install CPAN-Test-Dummy-Perl5-Make-CircDepeThree/;
like $r->err, qr/FAIL install CPAN-Test-Dummy-Perl5-Make-CircDepeTwo/;

like $r->log, qr/(Detected circular dependencies.*){3}/sm;

note $r->err;
note $r->log;

done_testing;
