# cpm's usage errors: a missing or unknown subcommand dies (exit 255) with cpm's message;
# an unknown option, an option without its value or a bad --final-install / --progress
# mode makes `cpm install` exit 1.
use v5.24;
use warnings;
use Capture::Tiny 'capture';
use File::Temp 'tempdir';
use Test::More;
use Bead::Test;

my $home = tempdir CLEANUP => 1;

sub cpm {
    my @argv = @_;
    my @cmd = Bead::Test::tool_cmd('cpm');
    my ($out, $err, $status) = capture {
        local %ENV = %ENV;
        delete $ENV{$_} for grep /^PERL_CPM_/, keys %ENV;
        $ENV{PERL5LIB} = Bead::Test::clean_perl5lib();
        $ENV{BEAD_HOME} = $home;
        chdir $home or die;
        system @cmd, @argv;
    };
    ($status >> 8, $err, $out);
}

subtest 'no subcommand' => sub {
    my ($exit, $err) = cpm();
    is $exit, 255, "dies";
    is $err, "Need subcommand, try `cpm --help`\n";
};

subtest 'unknown subcommand' => sub {
    my ($exit, $err) = cpm("bogus");
    is $exit, 255, "dies";
    is $err, "Unknown subcommand 'bogus', try `cpm --help`\n";
    ($exit, $err) = cpm("--bogus");
    is $exit, 255, "an option that's no subcommand dies too";
    is $err, "Missing subcommand, try `cpm --help`\n";
};

subtest 'install: bad options exit 1' => sub {
    my ($exit, $err) = cpm("install", "--home", $home, "--bogus", "Foo");
    is $exit, 1, "an unknown option";
    like $err, qr/^Unknown option: bogus$/m;
    ($exit, $err) = cpm("install", "--home", $home, "-w");
    is $exit, 1, "an option without its value";
    ($exit, $err) = cpm("install", "--home", $home, "--final-install=x", "Foo");
    is $exit, 1, "a --final-install that's no mode";
    like $err, qr/^Unknown --final-install mode 'x' \(expected: runtime, all\)$/m;
    ($exit, $err) = cpm("install", "--home", $home, "--progress=x", "Foo");
    is $exit, 1, "a --progress that's no mode";
    like $err, qr/^Unknown --progress mode 'x' \(expected: auto, tty, plain\)$/m;
};

subtest "install: options cpm doesn't have" => sub {
    for my $opt (qw(--help -h --sudo)) {
        my ($exit, $err, $out) = cpm("install", "--home", $home, $opt, "Foo");
        is $exit, 1, "$opt";
        (my $name = $opt) =~ s/^-+//;
        like $err, qr/^Unknown option: $name$/m;
        is $out, "", "nothing on stdout";
    }
};

subtest 'install: a value is needed behind the =' => sub {
    my ($exit, $err) = cpm("install", "--home", $home, "--mirror=", "Foo");
    is $exit, 1;
    like $err, qr/^Option mirror requires an argument$/m;
};

subtest 'install: options are checked before stdin is read' => sub {
    my @cmd = Bead::Test::tool_cmd('cpm');
    my $run = sub {
        my @argv = @_;
        my ($out, $err, $status) = capture {
            local %ENV = %ENV;
            delete $ENV{$_} for grep /^PERL_CPM_/, keys %ENV;
            $ENV{PERL5LIB} = Bead::Test::clean_perl5lib();
            $ENV{BEAD_HOME} = $home;
            chdir $home or die;
            open my $in, "<", "/dev/null" or die;
            open local *STDIN, "<&", $in or die;
            system @cmd, "install", "--home", $home, @argv;
        };
        ($status >> 8, $err);
    };
    my ($exit, $err) = $run->("-g", "--target-perl", "5.38", "-");
    is $exit, 255, "--target-perl with --global dies though stdin names nothing";
    is $err, "--target-perl option conflicts with --global option\n";
    ($exit, $err) = $run->("--top-level-phase=runtime,", "-");
    is $exit, 0, "an empty field at the end of --top-level-phase doesn't count" or diag $err;
    ($exit, $err) = $run->("--top-level-phase=,runtime", "-");
    is $exit, 255, "one at the start does";
    like $err, qr/^Unknown --top-level-phase '' /;
};

done_testing;
