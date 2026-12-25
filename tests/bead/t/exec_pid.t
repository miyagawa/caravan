# bead: bead exec and bead run (also as a script's #! line) replace themselves with the command (exec(2)), so a supervisor
# (runit, daemontools, systemd, Server::Starter) sees the command's own PID, signals and exit
# code: the PID the command prints is the one that was started.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use File::Basename ();

my $bead = Bead::Test::bead_bin();

my $app = cli(clean => 1);
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->cmd_ok($bead, "install");

sub started_pid {
    my @cmd = @_;
    my $dir = $app->dir->stringify;
    my $pid = open(my $fh, "-|") // die "fork: $!";
    if (!$pid) {
        chdir $dir or die;
        # what installing a script's environment says goes to stderr: not the test's output
        open STDERR, ">", "/dev/null" or die;
        exec "env", "BEAD_HOME=" . $app->dir->child(".state/bead-home"), @cmd or die "exec: $!";
    }
    my $out = do { local $/; <$fh> };
    close $fh;
    return ($pid, $out, $? >> 8);
}

my ($pid, $out, $code) = started_pid($bead, "exec", "perl", "-e", 'print $$; exit 3');
# env(1) execs too, so the started PID is the command's if nothing forks in between
is $out, $pid, "bead exec: the command has the started PID";
is $code, 3, "and its exit code";

($pid, $out, $code) = started_pid($bead, "run", "-e", 'print $$; exit 4');
is $out, $pid, "bead run: the same";
is $code, 4;

$app->write_file("app.pl", "=for cpanfile Try::Tiny\n\n=cut\n\nprint \$\$;\n");
started_pid($bead, "run", "app.pl");    # installs the script's environment
($pid, $out) = started_pid($bead, "run", "app.pl");
is $out, $pid, "bead run with a =for cpanfile block: the same";

# run directly through its #! line: the kernel runs env(1), which execs bead, which execs perl
{
    local $ENV{PATH} = File::Basename::dirname($bead) . ":$ENV{PATH}";
    $app->write_file("tool.pl", "#!/usr/bin/env -S bead run --script\n=for cpanfile Try::Tiny\n\n=cut\n\nuse Try::Tiny;\nprint \$\$;\nexit 5;\n");
    chmod 0755, $app->dir->child("tool.pl");
    started_pid("./tool.pl");
    ($pid, $out, $code) = started_pid("./tool.pl");
    is $out, $pid, "a script run by its bead run --script #! line: the same";
    is $code, 5;
}

done_testing;
