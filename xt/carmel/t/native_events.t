# bead: BEAD_EVENTS=json carries the whole run, the front ends' lines after the engine's
# included: a project install's summary, a rollout, cpm's "Installed N distributions" and the
# failed steps' log tails at the end
use strict;
use Test::More;
use File::Temp ();
use JSON::PP ();
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
my $bead = Bead::XT::bead_bin();

my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name, $version, $makefile_pl) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = $module) =~ s{::}{/}g;
    my $dir = "$src/$name-$version";
    mkdir $dir; mkdir "$dir/lib"; mkdir "$dir/lib/Bead";
    open my $pm, ">", "$dir/lib/$path.pm" or die; print $pm "package $module; our \$VERSION = '$version'; 1;\n"; close $pm;
    open my $mf, ">", "$dir/Makefile.PL" or die;
    print $mf $makefile_pl // "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '$version');\n";
    close $mf;
    system("tar", "czf", "$src/$name-$version.tar.gz", "-C", $src, "$name-$version") == 0 or die;
    "$src/$name-$version.tar.gz";
}
my $good   = dist("Bead-EvGood", "0.01");
my $broken = dist("Bead-EvBroken", "0.01", "die 'this dist does not build';\n");

my $events = File::Temp->new;
# the events of one command, by name
sub events {
    my %by;
    open my $fh, "<", $events->filename or die $!;
    while (<$fh>) {
        my $e = JSON::PP::decode_json($_);
        push @{ $by{$e->{event}} }, $e;
    }
    truncate $events->filename, 0;
    \%by;
}

subtest 'a project install: the summary, and a rollout' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::EvGood', url => 'file://$good';\n");
    my $lib = File::Temp::tempdir(CLEANUP => 1) . "/lib";
    $app->cmd_ok("env", "BEAD_EVENTS=json:$events", $bead, "install", "-L", $lib);
    like $app->stdout, qr/^Resolved 1 dist \(1 needed at run time\), built 1 in \S+\n \+ Bead-EvGood 0\.01\nCopied 1 dist into \Q$lib\E$/m, "the terminal lines as before";
    my $ev = events();
    my ($s) = @{ $ev->{summary} || [] };
    is_deeply [ @$s{qw(dists runtime built)} ], [ 1, 1, 1 ], "the summary's counts" or diag explain $ev->{summary};
    is_deeply $s->{added}, ["Bead-EvGood 0.01"], "and what the snapshot gained";
    my ($r) = @{ $ev->{rolled_out} || [] };
    is $r->{lib}, $lib, "the rollout's lib";
    is_deeply [ map $_->{dist}, @{ $r->{dists} } ], ["Bead-EvGood-0.01"], "and its dists";

    # json on stdout: every line is an event, the summary's too
    $app->cmd_ok("env", "BEAD_EVENTS=json", $bead, "install");
    my @lines = split /\n/, $app->stdout;
    is_deeply [ grep !/^\{"/, @lines ], [], "nothing but JSON on stdout" or diag $app->stdout;
    ok( (grep /"event":"summary"/, @lines), "the summary is one of them");
};

subtest 'a failed build: the failure summary' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::EvBroken', url => 'file://$broken';\n");
    $app->cmd("env", "BEAD_EVENTS=json:$events", $bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^---> Configuring Bead-EvBroken-0\.01 failed\. The end of its build log:$/m, "the tail on the terminal";
    my $ev = events();
    my ($f) = @{ $ev->{failures} || [] };
    is_deeply [ map $_->{step}, @{ $f->{failures} } ], ["Configuring Bead-EvBroken-0.01"], "the failures event names the step" or diag explain $ev->{failures};
    like $f->{failures}[0]{log}, qr/this dist does not build/, "with its log tail";
};

subtest 'cpm: the dists installed into the lib' => sub {
    my $app = cli(clean => 1);
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd_ok("env", "BEAD_EVENTS=json:$events", $bead, "cpm", "install", "-L", $lib, $good);
    like $app->stderr, qr/^---> Installed 1 distribution into \Q$lib\E$/m, "the terminal line as before";
    my ($i) = @{ events()->{installed} || [] };
    is_deeply [ @$i{qw(count lib kept)} ], [ 1, $lib, 0 ], "the installed event";
};

done_testing;
