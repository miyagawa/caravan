use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);

use Test::More;
use Bead::Test::Cpm;

subtest module_build => sub () {
    my $r = cpm_install 'Module::Build@0.4232';
    is $r->exit, 0;
    ok $r->installed_like(qr/^Module-Build-[^\|]+$/); # ported: was a cpm log match
    note $r->err;
};
subtest eumm => sub () {
    my $r = cpm_install 'ExtUtils::MakeMaker@7.22';
    is $r->exit, 0;
    ok $r->installed_like(qr/^ExtUtils-MakeMaker-[^\|]+$/); # ported: was a cpm log match
    note $r->err;
};
subtest eupxs => sub () {
    my $r = cpm_install 'ExtUtils::ParseXS@3.24';
    is $r->exit, 0;
    ok $r->installed_like(qr/^ExtUtils-ParseXS-[^\|]+$/); # ported: was a cpm log match
    note $r->err;
};
subtest eui => sub () {
    my $r = cpm_install 'ExtUtils::Install@2.02';
    is $r->exit, 0;
    ok $r->installed_like(qr/^ExtUtils-Install-[^\|]+$/); # ported: was a cpm log match
    note $r->err;
};

done_testing;
