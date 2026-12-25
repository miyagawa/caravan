use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);

use File::Spec;
use Test::More;
use Bead::Test::Cpm;

subtest no_meta => sub () {
    my $r = cpm_install "WWW::RobotRules::Extended";
    ok $r->installed_like(qr/^WWW-RobotRules-Extended-[^\|]+$/); # ported: was a cpm log match
};

subtest test => sub () {
    # Test::Requires only in test requires
    my $r = cpm_install "Data::Section::Simple";
    ok !$r->installed_like(qr/^Test-Requires-/); # ported: was a match on cpm's output

    $r = cpm_install "--no-test", "Data::Section::Simple";
    ok !$r->installed_like(qr/^Test-Requires-/); # ported: was a match on cpm's output

    with_same_local {
        cpm_install "ExtUtils::MakeMaker"; # no test for ExtUtils-MakeMaker
        $r = cpm_install "--test", "Data::Section::Simple";
        ok $r->installed_like(qr/^Test-Requires-/); # ported: was a match on cpm's output
    };
};

subtest range => sub () {
    my $r = cpm_install "CPAN::Test::Dummy::Perl5::Deps::VersionRange";
    is $r->exit, 0;
    ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-Deps-VersionRange-[^\|]+$/); # ported: was a cpm log match
};

subtest http => sub () {
    my $r = cpm_install "https://cpan.metacpan.org/authors/id/L/LE/LEONT/ExtUtils-Config-0.008.tar.gz";
    is $r->exit, 0;
    ok $r->installed_like(qr/^ExtUtils-Config-0\.008$/); # ported: was a cpm log match
};

subtest distfile => sub () {
    my $r = cpm_install "LEONT/ExtUtils-Config-0.008.tar.gz";
    is $r->exit, 0;
    ok $r->installed_like(qr/^ExtUtils-Config-0\.008$/); # ported: was a cpm log match
};

subtest use_install_command => sub () {
    plan skip_all => "bead installs from its artifact repository, never with make install (--use-install-command)";
    my $r = cpm_install "--use-install-command", "ExtUtils::Config\@0.008";
    is $r->exit, 0;
    like $r->log, qr/ExtUtils-Config-0\.008\| Executing .+(?:g?make(?:\.EXE)?|nmake(?:\.exe)?) install/i;

    $r = cpm_install "--use-install-command", "CPAN::Test::Dummy::Perl5::ModuleBuild\@0.001";
    is $r->exit, 0;
    like $r->log, qr/CPAN-Test-Dummy-Perl5-ModuleBuild-0\.001\| Executing .+ \.\/Build install/;
};

subtest configure => sub () {
    # https://github.com/Ovid/Test-Differences/issues/13
    # https://rt.cpan.org/Ticket/Display.html?id=119616
    my $r = cpm_install 'Lingua::EN::Inflect@1.900';
    is $r->exit, 0;
    note $r->log;
};

subtest core => sub () {
    my $r = cpm_install "strict";
    is $r->exit, 0;
    is_deeply [$r->installed], [], 'nothing to install'; # ported: was cpm's DONE line
};

done_testing;
