use strict;
use Test::More;
use Bead::Test::Cpanm;

# a dist that lists its own packages as prereqs (Bundle::CPAN does): they're left out
# (cpanminus PR #503)
my $stdout = run "--showdeps", "./testdist/SelfDep";
like last_build_log, qr/! SelfDep specifies its own modules as dependencies\./;
like last_build_log, qr/! Omitting.*SelfDep.*SelfDep::Also/;
unlike $stdout, qr/^SelfDep/m;

my (undef, undef, $exit) = run_L "./testdist/SelfDep";
is $exit, 0, "it installs";
like last_build_log, qr/Successfully installed SelfDep-1\.00/;

done_testing;
