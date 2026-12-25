use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;
use Bead::Test::Cpm;
use Path::Tiny;

my $cpanfile = Path::Tiny->tempfile;
$cpanfile->spew(<<'___');
requires 'Geo::IP', v1.45.0;
___

my $r = cpm_install "--cpanfile", "$cpanfile";
ok $r->installed_like(qr/^Geo-IP-[^\|]+$/); # ported: was a cpm log match
note explain $r;

done_testing;
