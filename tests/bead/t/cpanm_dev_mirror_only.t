# bead cpanm: --dev with --mirror-only or --from warns that it does nothing: dev releases
# are looked up on MetaCPAN, which those leave out (cpanminus #340)
use strict;
use Test::More;
use Bead::Test;

my $bead = Bead::Test::bead_bin();
my $home = Bead::Test::tempdir();
local $ENV{BEAD_HOME} = "$home/bead";
local $ENV{PERL_CPANM_HOME} = "$home/cpanm";
delete local $ENV{PERL_CPANM_OPT};

# an empty mirror: nothing is found, but the warning comes first
mkdir "$home/mirror";
my $out = `$bead cpanm --info --dev --from file://$home/mirror Some::Module 2>&1`;
like $out, qr/^! --dev has no effect with --mirror-only or --from/m;
$out = `$bead cpanm --info --dev --mirror file://$home/mirror --mirror-only Some::Module 2>&1`;
like $out, qr/^! --dev has no effect/m;
$out = `$bead cpanm --info --from file://$home/mirror Some::Module 2>&1`;
unlike $out, qr/--dev/, "not without --dev";

done_testing;
