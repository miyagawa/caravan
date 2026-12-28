# bead: a v-string range on a module whose dist has v-string versions. From cpanminus's
# xt/vstring_pkg.t.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");
# ported: cpanm's "Perl6::Str~v0.0.4" is the minimum v0.0.4
$app->run_ok("lib", "install", "-L", "lib", "Perl6::Str>=v0.0.4");
my($dist) = grep /^Perl6-Str-/, keys %{ installed($lib) };
like $dist, qr/^Perl6-Str-v0\.0\./, "installed Perl6-Str-v0.0.x";
ok module_file($lib, "Perl6::Str");

done_testing;
