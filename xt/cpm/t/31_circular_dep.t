use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;
use Copper::XT::Cpm;

# ported: cpm refuses runtime-only cycles (One -> Two -> Three -> One); copper builds
# them, since none of the three needs another to build, and installs all three
my $r = cpm_install 'CPAN::Test::Dummy::Perl5::Make::CircDepeOne', 'File::pushd';
is $r->exit, 0;
ok $r->installed_like(qr/^File-pushd-[^\|]+$/);
for my $n (qw(One Two Three)) {
    ok -f "@{[$r->local]}/lib/perl5/CPAN/Test/Dummy/Perl5/Make/CircDepe$n.pm", "CircDepe$n installed";
}

note $r->err;
note $r->log;

done_testing;
