use v5.24;
use warnings;
use Test::More;

use Caravan::Test::Cpm;

# cpm install -v shows each dist it resolves, fetches and installs, and what's up to date;
# caravan cpm install -v is caravan lib install -v, each dist's steps
with_same_local {
    my $r = cpm_install '-v', 'Try::Tiny';
    is $r->exit, 0 or diag $r->err;
    like $r->out . $r->err, qr/Try-Tiny-\d/, "names the dist";

    $r = cpm_install '-v', 'Try::Tiny';
    is $r->exit, 0 or diag $r->err;
    like $r->out . $r->err, qr/Try::Tiny is up to date\./, "then says it's up to date";
};

done_testing;
