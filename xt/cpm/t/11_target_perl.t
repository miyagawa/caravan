use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);

use Test::More;
plan skip_all => "copper's cpm doesn't support --target-perl (PER-15)";
use Copper::XT::Cpm;
use File::pushd 'tempd';
use Path::Tiny;
use version;

subtest test1 => sub () {
    my $guard = tempd;
    path("cpanfile")->spew(qq{requires "Module::Build";\n});
    my $r = cpm_install "--target-perl", "5.10.1";
    like $r->err, qr/WARN Module::Build used to be core/;
    is $r->exit, 0;
    note $r->err;
};

subtest test2 => sub () {
    my $guard = tempd;
    path("cpanfile")->spew(qq{requires 'HTTP::Tinyish';\n});
    my $r = cpm_install "--target-perl", "5.8.5";
    is $r->exit, 0;
    ok $r->installed_like(qr/^parent-[^\|]+$/); # ported: was a cpm log match
    note $r->err;
};

subtest test3 => sub () {
    my $guard = tempd;
    path("cpanfile")->spew(qq{requires 'HTTP::Tinyish';\n});
    my $r = cpm_install "--target-perl", "5.10.1";
    is $r->exit, 0;
    ok !$r->installed_like(qr/^parent-[^\|]+$/); # ported: was a cpm log match
    note $r->err;
};

done_testing;
