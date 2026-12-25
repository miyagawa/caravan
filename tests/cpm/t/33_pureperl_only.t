use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;

use Bead::Test::Cpm;

subtest basic => sub () {
    my $r = cpm_install '--pureperl-only', 'Scalar::Induce';
    is $r->exit, 0 or diag $r->err, $r->log;
    unlike $r->log, qr{cc.*Scalar.Induce\.o};
    note $r->log;
};

subtest env => sub () {
    local %ENV = %ENV;
    $ENV{PERL_MM_OPT} = "PUREPERL_ONLY=1";
    $ENV{PERL_MB_OPT} = "--pureperl-only";
    my $r = cpm_install 'Scalar::Induce';
    is $r->exit, 0 or diag $r->err, $r->log;
    unlike $r->log, qr{cc.*Scalar.Induce\.o};
    # ported: cpm logs the options it passes; bead turns them into --pp
    ok glob($r->home . "/builds/*-pp/*/Scalar-Induce-*"), "built into the pure-Perl artifact repository";
    note $r->log;
};

done_testing;
