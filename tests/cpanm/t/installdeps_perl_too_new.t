use strict;
use Test::More;
use Cwd ();
use Caravan::Test::Cpanm;

# caravan cpanm --installdeps . is caravan lib installdeps. The cpanfile's `requires 'perl'`
# isn't satisfied by the perl on PATH (5.099): the install fails, naming the requirement,
# and nothing goes into local/
{
    my $dir = Cwd::abs_path("testdist/cpanfile_perl_too_new");
    chdir $dir or die "chdir $dir: $!";
    my(undef, $err, $exit) = run "-L", "local", "--installdeps", ".";
    isnt $exit, 0, "the install fails";
    like $err, qr/^Needs perl 5\.099, you have 5\.\d+$/m, "naming the perl requirement";
    ok !-e "$dir/local", "nothing is copied into local/";
    chdir "../.." or die;
}

done_testing;
