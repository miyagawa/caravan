use strict;
use Bead::Test::Cpanm;
use Test::More;

# --format=dists spells a dist as Menlo's format_dist does: AUTHOR/FILE
my($out, $err) = run_L("--scandeps", "--format=dists", "Try::Tiny");
like $out, qr{^ETHER/Try-Tiny-[\d.]+\.tar\.gz$}m;
unlike $out, qr{^E/ET/}m;

done_testing;
