# caravan: an argument that isn't UTF-8 (a Latin-1 file name, say) doesn't panic caravan: a
# command caravan runs gets its bytes as they are, and caravan lib install fails on it as on any
# other path that isn't there
use strict;
use Test::More;
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $arg = "caf\xe9";

subtest 'caravan run passes the bytes on' => sub {
    my $app = cli(clean => 1);
    $app->run("run", "--", "perl", "-e", 'print unpack("H*", $ARGV[0])', $arg);
    unlike $app->stderr, qr/panicked/, "no panic";
    is $app->exit_code, 0, "the command ran" or diag $app->stderr;
    is $app->stdout, "636166e9", "with the argument's bytes";
};

subtest 'caravan lib install fails on it' => sub {
    my $app = cli(clean => 1);
    my $mirror = File::Temp::tempdir(CLEANUP => 1);
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->run("lib", "install", "--default-index", "file://$mirror", "-L", $lib, "./$arg.tar.gz");
    unlike $app->stderr, qr/panicked/, "no panic";
    is $app->exit_code, 2, "a path that isn't there" or diag $app->stderr;
    like $app->stderr, qr/^error: \.\/caf.*\.tar\.gz: no such file or directory$/m, "names it";
};

done_testing;
