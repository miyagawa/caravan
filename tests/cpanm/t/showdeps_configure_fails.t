use strict;
use Test::More;
use Bead::Test::Cpanm;

# --showdeps fails when the dist doesn't configure: what it could show is only what META
# says (cpanminus #433)
my ($out, $err, $exit) = run "--showdeps", "./testdist/ConfigureFails/";
isnt $exit, 0, "a failed configure fails --showdeps";
like $err, qr/Configuring .* failed/;

($out, $err, $exit) = run "--showdeps", "./testdist/HelloWorld-0.01/";
is $exit, 0, "one that configures doesn't";
like $out, qr/ExtUtils::MakeMaker/;

done_testing;
