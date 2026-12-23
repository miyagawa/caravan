use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;
use Copper::XT::Cpm;
use Path::Tiny ();

my $cpanfile = Path::Tiny->tempfile; $cpanfile->spew(<<'___');
on test => sub {
    recommends 'CPAN::Test::Dummy::Perl5::ModuleBuild';
    suggests 'CPAN::Test::Dummy::Perl5::StaticInstall';
};

on develop => sub {
    requires 'Parallel::Pipes';
    recommends 'File::pushd';
    suggests 'Try::Tiny';
};

on configure => sub {
    requires 'Devel::CheckBin';
};
___

subtest 'normal' => sub () {
    my $r = cpm_install '--cpanfile', $cpanfile;
    is $r->exit, 0;
    ok $r->installed_like(qr/^Devel-CheckBin-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^Parallel-Pipes-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^CPAN-Test-Dummy-Perl5-ModuleBuild-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^CPAN-Test-Dummy-Perl5-StaticInstall-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^File-pushd-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^Try-Tiny-[^\|]+$/); # ported: was a cpm log match
};

subtest 'develop' => sub () {
    my $r = cpm_install '--top-level-phase', 'develop', '--cpanfile', $cpanfile;
    is $r->exit, 0;
    ok !$r->installed_like(qr/^CPAN-Test-Dummy-Perl5-ModuleBuild-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^CPAN-Test-Dummy-Perl5-StaticInstall-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^Parallel-Pipes-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^File-pushd-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^Try-Tiny-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^Devel-CheckBin-[^\|]+$/); # ported: was a cpm log match
};

subtest 'recommends' => sub () {
    my $r = cpm_install '--top-level-relationship', 'recommends', '--cpanfile', $cpanfile;
    is $r->exit, 0;
    ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-ModuleBuild-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^CPAN-Test-Dummy-Perl5-StaticInstall-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^Parallel-Pipes-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^File-pushd-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^Try-Tiny-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^Devel-CheckBin-[^\|]+$/); # ported: was a cpm log match
};

subtest 'suggests' => sub () {
    my $r = cpm_install '--top-level-relationship', 'suggests', '--cpanfile', $cpanfile;
    is $r->exit, 0;
    ok !$r->installed_like(qr/^CPAN-Test-Dummy-Perl5-ModuleBuild-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-StaticInstall-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^Parallel-Pipes-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^File-pushd-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^Try-Tiny-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^Devel-CheckBin-[^\|]+$/); # ported: was a cpm log match
};

subtest 'mix1' => sub () {
    my $r = cpm_install
        '--top-level-phase', 'configure,test',
        '--top-level-relationship', 'requires,recommends',
        '--cpanfile', $cpanfile;
    is $r->exit, 0;
    ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-ModuleBuild-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^CPAN-Test-Dummy-Perl5-StaticInstall-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^Parallel-Pipes-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^File-pushd-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^Try-Tiny-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^Devel-CheckBin-[^\|]+$/); # ported: was a cpm log match
};

subtest 'mix2' => sub () {
    my $r = cpm_install
        '--top-level-phase', 'test,develop',
        '--top-level-relationship', 'requires,recommends,suggests',
        '--cpanfile', $cpanfile;
    is $r->exit, 0;
    ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-ModuleBuild-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^CPAN-Test-Dummy-Perl5-StaticInstall-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^Parallel-Pipes-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^File-pushd-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^Try-Tiny-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^Devel-CheckBin-[^\|]+$/); # ported: was a cpm log match
};

subtest 'with_develop compatibility' => sub () {
    my $r = cpm_install '--with-develop', '--cpanfile', $cpanfile;
    is $r->exit, 0;
    like   $r->err, qr/--with-develop is deprecated; use --top-level-phase and\/or --top-level-relationship instead\./;
    ok !$r->installed_like(qr/^CPAN-Test-Dummy-Perl5-ModuleBuild-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^CPAN-Test-Dummy-Perl5-StaticInstall-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^Parallel-Pipes-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^File-pushd-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^Try-Tiny-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^Devel-CheckBin-[^\|]+$/); # ported: was a cpm log match
};

subtest 'with_without compatibility' => sub () {
    my $r = cpm_install '--with-recommends', '--without-test', '--cpanfile', $cpanfile;
    is $r->exit, 0;
    like   $r->err, qr/--with-recommends is deprecated; use --top-level-phase and\/or --top-level-relationship instead\./;
    like   $r->err, qr/--without-test is deprecated; use --top-level-phase and\/or --top-level-relationship instead\./;
    ok !$r->installed_like(qr/^CPAN-Test-Dummy-Perl5-ModuleBuild-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^CPAN-Test-Dummy-Perl5-StaticInstall-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^Parallel-Pipes-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^File-pushd-[^\|]+$/); # ported: was a cpm log match
    ok !$r->installed_like(qr/^Try-Tiny-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^Devel-CheckBin-[^\|]+$/); # ported: was a cpm log match
};

done_testing;
