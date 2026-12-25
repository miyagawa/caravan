use strict;
use Test::More;
use Bead::Test::Cpanm;
use Cwd ();
use File::Temp qw(tempdir);

# a cpanfile url can be a path relative to the cpanfile: file:patches/x.tar.gz (as
# URI::file reads it), a plain patches/x.tar.gz, or file://patches/x.tar.gz
my $src = Cwd::abs_path("testdist/CPAN-Dummy-Test-PP");

for my $url ("file:patches/CPAN-Dummy-Test-PP-0.01.tar.gz", "patches/CPAN-Dummy-Test-PP-0.01.tar.gz", "file://patches/CPAN-Dummy-Test-PP-0.01.tar.gz") {
    my $project = Cwd::abs_path(tempdir(CLEANUP => 1));
    mkdir "$project/patches";
    mkdir "$project/build";
    my $dist = "$project/build/CPAN-Dummy-Test-PP-0.01";
    system("cp", "-R", $src, $dist) == 0 or die;
    system("tar", "-C", "$project/build", "-czf", "$project/patches/CPAN-Dummy-Test-PP-0.01.tar.gz",
        map "CPAN-Dummy-Test-PP-0.01/$_", qw(Makefile.PL META.json lib)) == 0 or die;

    open my $fh, ">", "$project/cpanfile" or die;
    print $fh "requires 'CPAN::Dummy::Test::PP', url => '$url';\n";
    close $fh;

    run "-L", "$project/local", "--installdeps", $project;
    like last_build_log, qr/installed CPAN-Dummy-Test-PP-0\.01/, $url;
    like last_build_log, qr!Fetching \Qfile://$project/patches/CPAN-Dummy-Test-PP-0.01.tar.gz\E!, "$url is relative to the cpanfile";
}

done_testing;
