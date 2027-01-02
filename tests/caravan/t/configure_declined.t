# caravan: a dist whose Makefile.PL or Build.PL exits 0 without writing a Makefile or Build
# script declines to configure on this system (the CPAN "N/A" convention: a C library it needs
# is missing, say). Caravan says so with the script's last lines and the log, not that its
# toolchain is too old (#48). A script that writes a Makefile but no MYMETA still gets that.
use strict;
use Test::More;
use Path::Tiny ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

local $ENV{CARAVAN_NO_AUDIT} = 1;
my $src = Path::Tiny->tempdir;
my $declines = "print qq{Looking for a compiler\\n};\nprint qq{Checking for libfoo...\\n};\nprint qq{\\n};\nprint qq{Cannot find -lfoo\\n};\nprint qq{NA: this distribution needs libfoo\\n};\nexit 0;\n";
sub dist {
    my ($name, $files, $requires) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = $module) =~ s{::}{/}g;
    my $dir = $src->child("$name-0.01");
    $dir->child("lib/$path.pm")->parent->mkpath;
    $dir->child("lib/$path.pm")->spew("package $module;\nour \$VERSION = '0.01';\n1;\n");
    my $req = join ", ", map { "'$_' => 0" } @{ $requires || [] };
    $files ||= { "Makefile.PL" => "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '0.01', PREREQ_PM => { $req });\n" };
    $dir->child($_)->spew($files->{$_}) for keys %$files;
    system("tar", "czf", "$src/$name-0.01.tar.gz", "-C", $src, "$name-0.01") == 0 or die;
    "$src/$name-0.01.tar.gz";
}
my $na    = dist("Caravan-NA", { "Makefile.PL" => $declines });
my $needs = dist("Caravan-NeedsNA", undef, ["Caravan::NA"]);
my $nab   = dist("Caravan-NABuild", { "Build.PL" => $declines, "META.json" => '{"name":"Caravan-NABuild","version":"0.01","meta-spec":{"version":2},"prereqs":{}}' });
my $fallback = dist("Caravan-NAFallback", { "Build.PL" => $declines, "Makefile.PL" => "use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Caravan::NAFallback', VERSION => '0.01', NO_MYMETA => 1);\n", "META.json" => '{"name":"Caravan-NAFallback","version":"0.01","meta-spec":{"version":2},"prereqs":{}}' });
my $dies  = dist("Caravan-Dies", { "Makefile.PL" => "print qq{Cannot find -lbar\\n};\nexit 1;\n" });

subtest 'Makefile.PL declines' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::NA', url => 'file://$na';\nrequires 'Caravan::NeedsNA', url => 'file://$needs';\n");
    $app->run("install");
    isnt $app->exit_code, 0, "the install fails";
    my $err = $app->stderr;
    like $err, qr{^! Caravan-NA-0\.01 declined to configure on this system: its Makefile\.PL exited without writing a Makefile\.\n  \| Checking for libfoo\.\.\.\n  \| Cannot find -lfoo\n  \| NA: this distribution needs libfoo\n  See \S+/Caravan-NA-0\.01\.log for details\.$}m, "the reason: its last three non-empty lines, and the log" or diag $err;
    unlike $err, qr/toolchain is too old|No MYMETA/, "no toolchain guess";
    unlike $err, qr/Configure failed/;
    like $err, qr/^error: Caravan::NA \(from \S+\) failed to build$/m;
    like $err, qr/^error: Caravan-NeedsNA-0\.01 \(for Caravan::NeedsNA\) wasn't built: what it needs failed \(Caravan::NA\)$/m, "its dependent says why";
    # stderr isn't a terminal: the configure step's tail, as for a script that fails
    like $err, qr/^Configuring Caravan-NA-0\.01 failed\. The end of its build log:\n  \| \$ .*Makefile\.PL\n  \| Looking for a compiler/m, "the step's tail" or diag $err;
};

subtest 'Build.PL declines' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::NABuild', url => 'file://$nab';\n");
    $app->run("install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^! Caravan-NABuild-0\.01 declined to configure on this system: its Build\.PL exited without writing a Build script\.\n  \| Checking for libfoo\.\.\.\n  \| Cannot find -lfoo\n  \| NA: this distribution needs libfoo$/m or diag $app->stderr;
    unlike $app->stderr, qr/toolchain is too old/;
};

subtest 'Build.PL declines, then Makefile.PL works' => sub {
    my $app = cli(clean => 1);
    # with a dist that fails, so the run lists its failed steps
    $app->write_cpanfile("requires 'Caravan::NAFallback', url => 'file://$fallback';\nrequires 'Caravan::Dies', url => 'file://$dies';\n");
    $app->run("install");
    isnt $app->exit_code, 0;
    # it wrote no MYMETA: the toolchain warning, with no failure tail from the Build.PL
    like $app->stderr, qr/^! Caravan-NAFallback-0\.01: No MYMETA file is found after configure/m;
    unlike $app->stderr, qr/NAFallback.*declined|NAFallback.*The end of its build log|Cannot find -lfoo/, "the Build.PL that declined isn't a failure" or diag $app->stderr;
    like $app->stderr, qr/^Configuring Caravan-Dies-0\.01 failed\. The end of its build log:/m, "the failure that is one" or diag $app->stderr;
};

subtest 'a script that fails: no toolchain guess either' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Dies', url => 'file://$dies';\n");
    $app->run("install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^! Configure failed for Caravan-Dies-0\.01\. See \S+ for details\.$/m or diag $app->stderr;
    unlike $app->stderr, qr/toolchain is too old|No MYMETA|declined/;
};

subtest 'caravan lib installdeps' => sub {
    my $app = cli(clean => 1);
    $app->write_file("Makefile.PL", $declines);
    $app->run("lib", "installdeps", "-L", "local");
    is $app->exit_code, 1, "fails";
    like $app->stderr, qr/declined to configure on this system: its Makefile\.PL exited without writing a Makefile\. Its requirements aren't known\.\n  \| Checking for libfoo\.\.\.\n  \| Cannot find -lfoo\n  \| NA: this distribution needs libfoo\n  See \S+ for details\./, "saying why" or diag $app->stderr;
    unlike $app->stderr, qr/toolchain is too old/;
};

subtest 'a dry run' => sub {
    my $app = cli(clean => 1);
    $app->run("lib", "install", "-L", "lib", "--dry-run", $na);
    isnt $app->exit_code, 0, "a target that declines fails the dry run";
    like $app->stderr, qr/^! Caravan-NA-0\.01 declined to configure on this system: its Makefile\.PL exited without writing a Makefile\. Its plan is only what its META says\.\n  \| Checking for libfoo\.\.\.\n  \| Cannot find -lfoo\n  \| NA: this distribution needs libfoo/m or diag $app->stderr;
};

done_testing;
