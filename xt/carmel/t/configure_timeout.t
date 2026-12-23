# bead: the configure/build/test timeouts count time without output, not total time (PER-69).
# Builds run side by side, so a Makefile.PL that keeps making progress (IO-Tty compiles a
# few hundred probes) can take longer than cpanm's 60s on a busy machine; one that goes
# silent is still stopped.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
my $bead = Bead::XT::bead_bin();

my $app = cli(clean => 1);
for my $d (["Slow-Steady", 'for (1..4) { print "probe $_\n"; sleep 1 }'], ["Slow-Silent", 'sleep 4']) {
    my ($name, $code) = @$d;
    (my $mod = $name) =~ s/-/::/;
    (my $path = $name) =~ s{-}{/};
    $app->dir->child("$name-0.01/lib/" . ($path =~ s{/[^/]+$}{}r))->mkpath;
    $app->write_file("$name-0.01/lib/$path.pm", "package $mod;\nour \$VERSION = '0.01';\n1;\n");
    $app->write_file("$name-0.01/Makefile.PL", "use ExtUtils::MakeMaker;\n\$| = 1;\n$code;\nWriteMakefile(NAME => '$mod', VERSION => '0.01');\n");
}

$app->cmd($bead, "cpanm", "--configure-timeout", 2, "-L", "lib", "./Slow-Steady-0.01");
is $app->exit_code, 0, "a configure printing every second runs past a 2s timeout" or diag $app->stderr;

$app->cmd($bead, "cpanm", "--configure-timeout", 2, "-L", "lib", "./Slow-Silent-0.01");
isnt $app->exit_code, 0, "a silent configure is stopped";
like $app->stderr . $app->stdout, qr/Configure failed for .*Slow-Silent/;

done_testing;
