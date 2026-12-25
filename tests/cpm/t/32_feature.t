use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;
use Bead::Test::Cpm;
use Path::Tiny ();
use version; # ported: was App::cpm::version

my $cpanfile = Path::Tiny->tempfile; $cpanfile->spew(<<'___');
requires 'File::pushd';

feature foo => sub {
    requires 'Data::Section::Simple';
    requires 'File::pushd', '< 1.014';
};
___

my ($r, $v);
my $V = qr/[0-9\._]+/;

$r = cpm_install '--cpanfile', $cpanfile;
is $r->exit, 0;
($v) = map { /^File-pushd-($V)$/ } $r->installed; # ported: was a cpm log match
$v = version->parse($v)->numify;
ok $v >= 1.014;
note $r->err;

$r = cpm_install '--cpanfile', $cpanfile, '--feature', 'foo';
is $r->exit, 0;
ok $r->installed_like(qr/^Data-Section-Simple-[^\|]+$/); # ported: was a cpm log match
($v) = map { /^File-pushd-($V)$/ } $r->installed; # ported: was a cpm log match
$v = version->parse($v)->numify;
ok $v < 1.014;
note $r->err;

done_testing;
