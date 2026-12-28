use strict;
use Test::More;
use Cwd ();
use Caravan::Test::Cpanm;

# caravan cpanm --installdeps . is caravan install in the project (-L local: --local). The
# cpanfile's `requires 'perl'` picks the perl for the project, and no perl satisfies 5.099:
# the install fails, naming the requirement, before anything is built
{
    my $dir = Cwd::abs_path("testdist/cpanfile_perl_too_new");
    chdir $dir or die "chdir $dir: $!";
    my(undef, $err, $exit) = run "-L", "local", "--installdeps", ".";
    isnt $exit, 0, "the install fails";
    like $err, qr/cpanfile requires perl 5\.099/, "naming the perl requirement";
    ok !-e "$dir/local", "nothing is copied into local/";
    chdir "../.." or die;
}

done_testing;
