use strict;
use Test::More;
use Bead::XT::Cpanm;

my $output = run "--showdeps", "./testdist/MI-EUMM/";
like $output, qr/ExtUtils::MakeMaker/;

done_testing;

