use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;
use Bead::Test::Cpm;

my $r = cpm_install "--configure-timeout", 2,
    "https://github.com/skaji/CPAN-Test-Dummy-Perl5-SleepSteps.git",
    "File::pushd";
isnt $r->exit, 0;
ok $r->installed_like(qr/^File-pushd-[^\|]+$/); # ported: was a cpm log match
like $r->err, qr{Configure failed for CPAN-Test-Dummy-Perl5-SleepSteps}; # ported: was cpm's FAIL line
like $r->err, qr{See .* for details};

like $r->log, qr{\QTimed out (no output for 2s)};
note $r->log;

done_testing;
