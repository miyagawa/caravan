# caravan: the line for a dist that doesn't build is the main CLI's in a project install, a tool
# install and a lib install ("Installing Foo failed. See LOG for details.", with no "Retry
# with --force"), with or without CARAVAN_EVENTS.
use strict;
use Test::More;
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();

my $src = File::Temp::tempdir(CLEANUP => 1);
my $dir = "$src/Caravan-NoMake-0.01";
mkdir $dir; mkdir "$dir/lib"; mkdir "$dir/lib/Caravan"; mkdir "$dir/script";
open my $pm, ">", "$dir/lib/Caravan/NoMake.pm" or die; print $pm "package Caravan::NoMake; our \$VERSION = '0.01'; 1;\n"; close $pm;
open my $sc, ">", "$dir/script/caravan-nomake" or die; print $sc "#!perl\nprint 1;\n"; close $sc;
open my $mf, ">", "$dir/Makefile.PL" or die;
print $mf "use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Caravan::NoMake', VERSION => '0.01', EXE_FILES => ['script/caravan-nomake']);\nsub MY::postamble { qq{pure_all ::\n\tfalse\n} }\n";
close $mf;
my $dp = "$src/dp";
system("mkdir", "-p", "$dp/authors/id/C/CA/CARAVAN", "$dp/modules") == 0 or die;
system("tar", "czf", "$dp/authors/id/C/CA/CARAVAN/Caravan-NoMake-0.01.tar.gz", "-C", $src, "Caravan-NoMake-0.01") == 0 or die;
open my $idx, "|-", "gzip > $dp/modules/02packages.details.txt.gz" or die;
print $idx "File: 02packages.details.txt\nLine-Count: 1\n\nCaravan::NoMake 0.01 C/CA/CARAVAN/Caravan-NoMake-0.01.tar.gz\n";
close $idx;

my $main = qr/Installing Caravan::NoMake failed\. See \S+ for details\.(?! Retry)/;

my @index = ("--default-index", "file://$dp");
my @cases = (
    ["a project install", sub { $_[0]->write_cpanfile("requires 'Caravan::NoMake';\n"); ("install", @index) }],
    ["a tool install", sub { ("tool", "install", @index, "Caravan::NoMake") }],
    ["a lib install", sub { ("lib", "install", @index, "-L", "l", "Caravan::NoMake") }],
);
for my $c (@cases) {
    my ($name, $setup) = @$c;
    for my $events ("", "file", "stdout") {
        my $app = cli(clean => 1);
        my @cmd = $setup->($app);
        my $file = $app->dir . "/events.json";
        my @env = $events eq "file" ? ("CARAVAN_EVENTS=json:$file") : $events eq "stdout" ? ("CARAVAN_EVENTS=json") : ();
        $app->cmd("env", "CARAVAN_TOOL_BIN_DIR=" . $app->dir . "/bin", @env, $caravan, @cmd);
        my $what = $name . ($events ? " with CARAVAN_EVENTS to $events" : "");
        isnt $app->exit_code, 0, "$what fails";
        # the terminal's lines and the JSON events (caravan tool install sends both to stderr)
        my $text = $app->stdout . $app->stderr;
        if ($events eq "file") {
            open my $fh, "<", $file or die "$file: $!";
            local $/; $text .= <$fh>;
        }
        like $text, $main, "$what: the main CLI's line" or diag $app->stdout, $app->stderr;
        unlike $text, qr/Retry with --force/, "$what: no --force for a build failure";
    }
}

done_testing;
