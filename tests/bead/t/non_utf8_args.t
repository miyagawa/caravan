# bead: an argument that isn't UTF-8 (a Latin-1 file name, say) doesn't panic bead: a
# command bead runs gets its bytes as they are, and a front end fails on it as on any
# other name that isn't there
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $arg = "caf\xe9";

subtest 'bead run passes the bytes on' => sub {
    my $app = cli(clean => 1);
    $app->cmd($bead, "run", "--", "perl", "-e", 'print unpack("H*", $ARGV[0])', $arg);
    unlike $app->stderr, qr/panicked/, "no panic";
    is $app->exit_code, 0, "the command ran" or diag $app->stderr;
    is $app->stdout, "636166e9", "with the argument's bytes";
};

subtest 'bead cpanm fails on it as cpanm does' => sub {
    my $app = cli(clean => 1);
    my $mirror = File::Temp::tempdir(CLEANUP => 1);
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd($bead, "cpanm", "--mirror", "file://$mirror", "--mirror-only", "-L", $lib, "./$arg.tar.gz");
    unlike $app->stderr, qr/panicked/, "no panic";
    is $app->exit_code, 1, "cpanm's exit status for a target that isn't found";
    like $app->stderr, qr/Couldn't find module or a distribution/, "and its message";
};

done_testing;
