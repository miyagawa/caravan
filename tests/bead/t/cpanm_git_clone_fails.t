# bead cpanm: a git target that doesn't clone fails with git's reason, and no
# "Couldn't find module or a distribution" after it (cpanminus #447)
use strict;
use Test::More;
use Bead::Test;

my $bead = Bead::Test::bead_bin();
my $home = Bead::Test::tempdir();
local $ENV{BEAD_HOME} = "$home/bead";
local $ENV{PERL_CPANM_HOME} = "$home/cpanm";
delete local $ENV{PERL_CPANM_OPT};

my $out = `$bead cpanm -L $home/l file://$home/no-such-repo.git 2>&1`;
isnt $?, 0, "the install fails";
like $out, qr/^! Failed cloning git repository file:\S+no-such-repo\.git: /m, "git's reason";
unlike $out, qr/Couldn't find module or a distribution/, "and nothing after it";

done_testing;
