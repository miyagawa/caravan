# bead: the line for a dist that doesn't build is the main CLI's in a project install, a tool
# install and a lib install ("Installing Foo failed. See LOG for details."), and cpanm's in
# the cpm front end ("... Retry with --force to force install it.", in build.log and the
# events: its terminal has cpm's FAIL lines), with or without BEAD_EVENTS.
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();

my $src = File::Temp::tempdir(CLEANUP => 1);
my $dir = "$src/Bead-NoMake-0.01";
mkdir $dir; mkdir "$dir/lib"; mkdir "$dir/lib/Bead"; mkdir "$dir/script";
open my $pm, ">", "$dir/lib/Bead/NoMake.pm" or die; print $pm "package Bead::NoMake; our \$VERSION = '0.01'; 1;\n"; close $pm;
open my $sc, ">", "$dir/script/bead-nomake" or die; print $sc "#!perl\nprint 1;\n"; close $sc;
open my $mf, ">", "$dir/Makefile.PL" or die;
print $mf "use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Bead::NoMake', VERSION => '0.01', EXE_FILES => ['script/bead-nomake']);\nsub MY::postamble { qq{pure_all ::\n\tfalse\n} }\n";
close $mf;
my $dp = "$src/dp";
system("mkdir", "-p", "$dp/authors/id/B/BE/BEAD", "$dp/modules") == 0 or die;
system("tar", "czf", "$dp/authors/id/B/BE/BEAD/Bead-NoMake-0.01.tar.gz", "-C", $src, "Bead-NoMake-0.01") == 0 or die;
open my $idx, "|-", "gzip > $dp/modules/02packages.details.txt.gz" or die;
print $idx "File: 02packages.details.txt\nLine-Count: 1\n\nBead::NoMake 0.01 B/BE/BEAD/Bead-NoMake-0.01.tar.gz\n";
close $idx;

my $main = qr/Installing Bead::NoMake failed\. See \S+ for details\.(?! Retry)/;
my $cpanm = qr/Installing Bead::NoMake failed\. See \S+ for details\. Retry with --force to force install it\./;

my @index = ("--default-index", "file://$dp");
my @cases = (
    ["a project install", 1, sub { $_[0]->write_cpanfile("requires 'Bead::NoMake';\n"); ("install", @index) }],
    ["a tool install", 1, sub { ("tool", "install", @index, "Bead::NoMake") }],
    ["a lib install", 1, sub { ("lib", "install", @index, "-L", "l", "Bead::NoMake") }],
    ["a cpm install", 0, sub { ("cpm", "install", "--resolver", "02packages,file://$dp", "-L", "l", "Bead::NoMake") }],
);
for my $c (@cases) {
    my ($name, $is_main, $setup) = @$c;
    for my $events ("", "file", "stdout") {
        my $app = cli(clean => 1);
        my @cmd = $setup->($app);
        my $file = $app->dir . "/events.json";
        my @env = $events eq "file" ? ("BEAD_EVENTS=json:$file") : $events eq "stdout" ? ("BEAD_EVENTS=json") : ();
        $app->cmd("env", "BEAD_TOOL_BIN_DIR=" . $app->dir . "/bin", @env, $bead, @cmd);
        my $what = $name . ($events ? " with BEAD_EVENTS to $events" : "");
        isnt $app->exit_code, 0, "$what fails";
        # the terminal's lines and the JSON events (bead tool install sends both to stderr)
        my $text = $app->stdout . $app->stderr;
        if ($events eq "file") {
            open my $fh, "<", $file or die "$file: $!";
            local $/; $text .= <$fh>;
        }
        # cpm's terminal has its own FAIL lines; the engine's line is in the build.log it names
        if (!$is_main) {
            like $app->stderr, qr/^See \S+build\.log for details\.$/m, "$what: cpm's own ending" or diag $app->stderr;
            unlike $app->stderr, qr/Installing Bead::NoMake failed/, "$what: not the engine's line on the terminal";
            my ($log) = $app->stderr =~ /^See (\S+) for details\.$/m;
            if ($log && open my $fh, "<", $log) { local $/; $text .= <$fh> }
        }
        if ($is_main) {
            like $text, $main, "$what: the main CLI's line" or diag $app->stdout, $app->stderr;
            unlike $text, qr/Retry with --force/, "$what: no --force for a build failure";
        } else {
            like $text, $cpanm, "$what: cpanm's line" or diag $app->stdout, $app->stderr;
        }
    }
}

done_testing;
